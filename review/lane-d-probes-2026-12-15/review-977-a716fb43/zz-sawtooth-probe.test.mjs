// LANE-D PROBE (scratch only, never committed). Index-encoded sawtooth, Poema
// human and agent edits at fractional sample positions, 29.97 and 59.94.
// Expected index = i + (f >= 0.5), from the exact tick clocks only.
import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import {execFileSync} from 'node:child_process';
import {isolate,loadServer,fakeAsset} from './helpers.mjs';
isolate();
const {store,timeline:T}=await loadServer(['store','timeline']);
const {startFilmcraftRuntime}=await import('../server/nle/filmcraft-runtime.js');
const {readNativeDocument}=await import('../server/nle/filmcraft-document.js');
const {applyHumanEdit}=await import('../server/routes/edits.js');
const {executeTool}=await import('../server/agent/tools.js');
const {readNativeTimeline}=await import('../server/nle/filmcraft-projection.js');
const TPS=254016000000n,SR=48000n,SAMPLE=TPS/SR;
const rates=[{wire:'30000/1001',num:30000n},{wire:'60000/1001',num:60000n}];
const seq=d=>d.project.items[d.activeSequence].kind.Sequence;
const STEP=8,BASE=4096;
function ownPCM(file){
 const n=8*48000,data=Buffer.alloc(n*4),header=Buffer.alloc(44);
 for(let i=0;i<n;i++){data.writeInt16LE((i%BASE)*STEP-16384,i*4);data.writeInt16LE((Math.floor(i/BASE)%BASE)*STEP-16384,i*4+2);}
 header.write('RIFF');header.writeUInt32LE(data.length+36,4);header.write('WAVEfmt ',8);header.writeUInt32LE(16,16);header.writeUInt16LE(1,20);header.writeUInt16LE(2,22);header.writeUInt32LE(48000,24);header.writeUInt32LE(192000,28);header.writeUInt16LE(4,32);header.writeUInt16LE(16,34);header.write('data',36);header.writeUInt32LE(data.length,40);
 fs.writeFileSync(file,Buffer.concat([header,data]));
}
const decodeIndex=(l,r)=>{const a=(l*32768+16384)/STEP,b=(r*32768+16384)/STEP,ra=Math.round(a),rb=Math.round(b);return{index:ra+BASE*rb,err:Math.max(Math.abs(a-ra),Math.abs(b-rb))*STEP,silent:l===0&&r===0};};
const nearest=x=>{const r=((x%SAMPLE)+SAMPLE)%SAMPLE;return (x-r)/SAMPLE+(2n*r>=SAMPLE?1n:0n);};

async function fixture(t,rate,rec=10n,src=0){
 if(!process.env.POEMA_FILMCRAFT_NATIVE_BIN){t.skip('no native');return null;}
 const dir=fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(),'lane-d-saw-')));t.after(()=>fs.rmSync(dir,{recursive:true,force:true}));
 const picture=path.join(dir,'picture.mov'),sound=path.join(dir,'sound.wav');ownPCM(sound);const fps=Number(rate.num)/1001,frame=TPS*1001n/rate.num;
 execFileSync('ffmpeg',['-v','error','-f','lavfi','-i',`testsrc2=size=96x64:rate=${rate.wire}`,'-t','2.002','-an','-c:v','prores_ks','-profile:v','0','-pix_fmt','yuv422p10le',picture],{timeout:60000,stdio:'pipe'});
 const storage=async()=>({ok:true}),runtime=await startFilmcraftRuntime({binary:process.env.POEMA_FILMCRAFT_NATIVE_BIN,directory:dir,storage,environment:{...process.env}});t.after(()=>runtime.close());
 await runtime.client.execute('file.newProject',{name:'Lane D sawtooth'});
 const p=store.createProject('Lane D sawtooth '+rate.wire,{settings:{fps,width:96,height:64}});
 p.media=[fakeAsset({id:'v',filename:'picture.mov',src_path:picture,duration:2.002,audio:false,video:{fps,width:96,height:64}}),fakeAsset({id:'a',filename:'sound.wav',src_path:sound,duration:8,audio:true,kind:'audio',video:null})];store.writeProject(p);
 const tl=T.applyOps(p,store.readTimeline(p),[{type:'add_clip',asset_id:'v',source_in:0,source_out:2.002,video_only:true},{type:'add_audio_bed',asset_id:'a',track:'a1',timeline_start:Number(rec*frame)/Number(TPS),source_in:Number(BigInt(src)*frame)/Number(TPS),source_out:Number(BigInt(src)*frame)/Number(TPS)+1.001,gain_db:0,fade_in:0,fade_out:0}],'agent').timeline;
 tl.version=1;store.writeTimelineVersion(p,tl);store.setCurrentVersion(p,1);store.writeProject(p);await store.activateFilmcraftProject(p.id,{runtime,records:dir,storage,extentPolicy:'poema'});
 const proj=store.readProject(p.id),cur=await readNativeTimeline(runtime.client,proj),bed=cur.tracks.filter(x=>x.kind==='audio').flatMap(x=>x.clips||[])[0];
 return{dir,runtime,p:proj,bed,frame,fps};
}
const F=(fr,f)=>Number(BigInt(f)*fr)/Number(TPS);

const cases={
 none:()=>[],
 setStart13:(f)=>[{type:'set_start',clip_id:f.bed.id,timeline_start:F(f.frame,13)}],
 headTrim3:(f)=>[{type:'trim_clip',clip_id:f.bed.id,source_in:F(f.frame,3),source_out:1.001}],
 bladeLiftTail:(f)=>[{type:'blade',clip_id:f.bed.id,at:F(f.frame,17)}],
 bladeTwoLiftMid:(f)=>[{type:'blade',clip_id:f.bed.id,at:F(f.frame,17)},{type:'blade',clip_id:f.bed.id,at:F(f.frame,24)}],
};
async function apply(f,author,ops,liftWhich){
 const run={project:f.p,seqId:f.p.activeTimeline,working:null,editCount:0,brief:'Lane D sawtooth',emit:()=>{}};
 const doOps=async o=>{if(author==='human'){const r=await applyHumanEdit(store.readProject(f.p.id),o);if(r?.error||r?.refused)throw new Error(JSON.stringify(r.error||r.refused));return r;}await executeTool(run,'get_timeline',{});const r=await executeTool(run,'apply_edit',{ops:o});if(r.error)throw new Error(JSON.stringify(r.error));return r;};
 if(ops.length)await doOps(ops);
 if(liftWhich!==undefined){
  const cur=await readNativeTimeline(f.runtime.client,store.readProject(f.p.id)),pieces=cur.tracks.filter(x=>x.kind==='audio').flatMap(x=>x.clips||[]).sort((a,b)=>a.timeline_start-b.timeline_start);
  await doOps([{type:'lift_clips',clip_ids:[pieces[liftWhich].id]}]);
 }
}
const nativeCases={
 importRec13Src3:async()=>{},
 nativeMove13:async f=>{const d=await readNativeDocument(f.runtime.client),q=seq(d),c=q.audio_tracks[0].items[0];await f.runtime.client.execute('timeline.move',{moves:[{clip:Number(c.id),track:Number(q.audio_tracks[0].id),time:Number(13n*f.frame)}],insert:false,linked:false,copy:false});},
 nativeRazor17TrimIn:async f=>{const d=await readNativeDocument(f.runtime.client),q=seq(d),c=q.audio_tracks[0].items[0],tr=Number(q.audio_tracks[0].id);await f.runtime.client.execute('timeline.razor',{clip:Number(c.id),track:tr,time:Number(17n*f.frame)});const d2=await readNativeDocument(f.runtime.client),items=seq(d2).audio_tracks[0].items.slice().sort((a,b)=>Number(BigInt(a.start)-BigInt(b.start)));await f.runtime.client.execute('timeline.trim',{clip:Number(items[1].id),edge:'in',mode:'regular',deltaFrames:3,linked:false});},
};
const all=[];for(const author of ['human','agent'])for(const name of Object.keys(cases))all.push({author,name});for(const name of Object.keys(nativeCases))all.push({author:'native',name});
for(const rate of rates)for(const {author,name} of all)test(`LANE-D sawtooth ${rate.wire} ${author} ${name}`,{timeout:300000},async t=>{
 const f=name==='importRec13Src3'?await fixture(t,rate,13n,3):name.startsWith('native')?await fixture(t,rate,11n,1):await fixture(t,rate);if(!f)return;
 const ops=cases[name]||(()=>[]);const lift=name==='bladeLiftTail'?1:name==='bladeTwoLiftMid'?1:undefined;
 let applied='ok';try{if(author==='native')await nativeCases[name](f);else await apply(f,author,ops(f),lift);}catch(e){applied='ERR '+String(e.message).slice(0,160);}
 const doc=await readNativeDocument(f.runtime.client),items=seq(doc).audio_tracks.flatMap(tr=>tr.items).filter(x=>x.enabled!==false);
 const geo=items.map(x=>({start:BigInt(x.start),src:BigInt(x.source_in),dur:BigInt(x.duration),speed:x.speed,eo:BigInt(x.source_end_offset??0)}));
 const out=path.join(f.dir,'saw.mov');await f.runtime.client.execute('file.exportMedia',{path:out,format:'prores',proresProfile:'proxy',hardwareEncoding:'off',audio:true,wait:true});
 const pcm=execFileSync('ffmpeg',['-v','error','-i',out,'-map','0:a:0','-f','f32le','-'],{timeout:60000,maxBuffer:32*1024*1024}),n=pcm.length/8;
 const program=TPS*2002n/1000n,wantN=Number(program/SAMPLE);
 let misses=0,silentMiss=0,maxErr=0,first=null,audible=0,fracHalfUp=0;
 const windows=geo.map(g=>({...g,a:nearest(g.start),b:nearest(g.start+g.dur)}));
 for(let i=0;i<n;i++){
  const at=BigInt(i)*SAMPLE,w=windows.find(g=>BigInt(i)>=g.a&&BigInt(i)<g.b);
  const got=decodeIndex(pcm.readFloatLE(i*8),pcm.readFloatLE(i*8+4));
  if(!w){if(!got.silent){silentMiss++;if(!first)first={i,want:'silence',got:got.index};}continue;}
  audible++;const clock=w.src+at-w.start,r=((clock%SAMPLE)+SAMPLE)%SAMPLE,fl=(clock-r)/SAMPLE,want=Number(fl+(2n*r>=SAMPLE?1n:0n));if(2n*r>=SAMPLE&&r)fracHalfUp++;
  maxErr=Math.max(maxErr,got.err);if(got.index!==want||got.silent){misses++;if(!first)first={i,want,got:got.index,silent:got.silent};}
 }
 const sampleExactPieces=windows.map(w=>String(w.b-w.a)).join('+');
 t.diagnostic(`LANE-D SAW rate=${rate.wire} author=${author} case=${name} apply=${applied} pieces=${geo.length} geo=${geo.map(g=>`[start=${g.start/f.frame}f+${g.start%f.frame} src=${g.src/f.frame}f+${g.src%f.frame} dur=${g.dur/f.frame}f+${g.dur%f.frame} speed=${g.speed}]`).join('')} len=${n}/${wantN} audible=${audible} roundedUp=${fracHalfUp} misses=${misses} strayNonSilence=${silentMiss} maxDecodeErrLSB=${maxErr.toFixed(3)} windows=${sampleExactPieces} first=${JSON.stringify(first)}`);
 assert.equal(n,wantN,'sample-exact export length');
 assert.equal(misses,0);assert.equal(silentMiss,0);
});
