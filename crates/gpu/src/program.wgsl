// Program only. Each output pixel is evaluated at the same inverse-mapped
// source position as Image::transformed. No hardware filtering or sRGB store.
@group(0) @binding(0) var y_plane: texture_2d<f32>;
@group(0) @binding(1) var cb_plane: texture_2d<f32>;
@group(0) @binding(2) var cr_plane: texture_2d<f32>;
@group(0) @binding(3) var alpha_plane: texture_2d<f32>;
@group(0) @binding(4) var below: texture_2d<f32>;
struct Params {
    kr: f32, kb: f32, code_scale: f32, opacity: f32,
    shift_x: u32, shift_y: u32, has_alpha: u32, has_back: u32,
    y0: u32, cb0: u32, alpha0: u32, x0: u32,
    row0: u32, linear: u32, zero: u32, pad: u32,
    lut: array<f32>,
}
@group(0) @binding(5) var<storage,read> u: Params;

@vertex fn vs(@builtin(vertex_index) i:u32) -> @builtin(position) vec4<f32> {
    return vec4(vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u))*2.0-1.0,0.0,1.0);
}

// Materialize the f32 result before the next operation. Without an integer
// boundary Metal can fuse the multiply and add across a LUT threshold.
fn rounded(v:f32)->f32 { return bitcast<f32>(bitcast<u32>(v)^u.zero); }
fn rounded4(v:vec4<f32>)->vec4<f32> { return bitcast<vec4<f32>>(bitcast<vec4<u32>>(v)^vec4<u32>(u.zero)); }

fn significand(n:u32)->u32 { return (n & 8388607u) | 8388608u; }

// Green is divided by Kg (between 0.5 and 1). Metal's reciprocal
// multiplication can differ from f32 division by an ulp. Compare the
// product with the numerator in integer significands. Their difference
// fits in the low word, even when the two products wrap. Break ties to even.
fn green(n:f32, kg:f32)->f32 {
    if n<=0.0 {return 0.0;}
    if n>=kg {return 1.0;}
    let a=bitcast<u32>(n);
    let b=significand(bitcast<u32>(kg));
    let q=bitcast<u32>(n/kg);
    let shift=24u-((q>>23u)-(a>>23u));
    let delta=bitcast<i32>(significand(q)*b-(significand(a)<<shift));
    let twice=2*abs(delta);
    let adjust=twice>i32(b) || (twice==i32(b) && (q&1u)!=0u);
    return bitcast<f32>(select(q,select(q+1u,q-1u,delta>0),adjust));
}

fn transfer(v:vec3<f32>, offset:u32)->vec3<f32> {
    let scaled=rounded4(vec4(clamp(v,vec3(0.),vec3(1.))*4095.,1.));
    let i=vec3<u32>(scaled.rgb+0.5)+offset;
    return vec3(u.lut[i.x],u.lut[i.y],u.lut[i.z]);
}

fn tap(at:vec2<i32>)->vec4<f32> {
    if any(at<vec2(0)) || any(at>=vec2<i32>(textureDimensions(y_plane))) {return vec4(0.);}
    let raw=textureLoad(y_plane,at,0);
    if u.linear!=0u {return raw;}
    let cc=at>>vec2(u.shift_x,u.shift_y);
    let y=u.lut[u.y0+u32(round(raw.r*u.code_scale))];
    let cb=u.lut[u.cb0+u32(round(textureLoad(cb_plane,cc,0).r*u.code_scale))];
    let cr=u.lut[u.cb0+u32(round(textureLoad(cr_plane,cc,0).r*u.code_scale))];
    let kg=rounded(1.0-u.kr)-u.kb;
    let r=y+rounded(2.0*(1.0-u.kr)*cr);
    let b=y+rounded(2.0*(1.0-u.kb)*cb);
    let g=green(rounded(rounded(y-rounded(u.kr*r))-rounded(u.kb*b)),kg);
    var a=1.;
    if u.has_alpha!=0u {a=u.lut[u.alpha0+u32(round(textureLoad(alpha_plane,at,0).r*u.code_scale))];}
    return vec4(transfer(vec3(r,g,b),0u)*a,a);
}

fn interpolate(a:vec4<f32>,b:vec4<f32>,f:f32)->vec4<f32>{
    return rounded4(a+rounded4((b-a)*f));
}

fn layer(pos:vec4<f32>)->vec4<f32>{
    let dst=vec2<u32>(pos.xy);
    let q=vec2(u.lut[u.x0+dst.x],u.lut[u.row0+dst.y])-0.5;
    let i=vec2<i32>(floor(q));
    let f=fract(q);
    var v=tap(i);
    if any(f!=vec2(0.)){
        let top=interpolate(v,tap(i+vec2(1,0)),f.x);
        let bottom=interpolate(tap(i+vec2(0,1)),tap(i+1),f.x);
        v=interpolate(top,bottom,f.y);
    }
    v=rounded4(v*u.opacity);
    if u.has_back!=0u {
        v=rounded4(v+rounded4(textureLoad(below,vec2<i32>(dst),0)*(1.0-v.a)));
    }
    return v;
}

@fragment fn intermediate(@builtin(position) pos:vec4<f32>)->@location(0) vec4<f32>{
    return layer(pos);
}
@fragment fn display(@builtin(position) pos:vec4<f32>)->@location(0) vec4<f32>{
    let v=layer(pos);
    // The opaque Program monitor presents the stack over black. Keeping
    // premultiplication here preserves opacity fades on the bottom layer.
    return vec4(transfer(v.rgb,4096u),1.);
}
