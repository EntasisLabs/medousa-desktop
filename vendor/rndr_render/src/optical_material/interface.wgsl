// Lossless dielectric interfaces used by the shared analytical material.
// Specialized lab diagnostics retain the accepted equivalent reference equations.
// Explicit Snell discriminant. A zero vector is no transmission, never sampled.
fn snell(d: vec3<f32>, n: vec3<f32>, eta: f32) -> vec3<f32> {
    let c = -dot(d,n);
    let k = 1.0 - eta*eta*(1.0-c*c);
    if (c < 0.0 || k < 0.0) { return vec3<f32>(0.0); }
    return normalize(eta*d + (eta*c-sqrt(k))*n);
}
struct Split {reflected:vec3<f32>,transmitted:vec3<f32>,r:f32,tir:bool}
fn split(d:vec3<f32>,n:vec3<f32>,n1:f32,n2:f32)->Split {
    let c=clamp(-dot(d,n),0.0,1.0);let refl=normalize(d+2.0*c*n);
    if(n1==n2) {return Split(refl,d,0.0,false);}
    let eta=n1/n2;let k=1.0-eta*eta*(1.0-c*c);
    if(k<0.0) {return Split(refl,vec3<f32>(0.0),1.0,true);}
    let ct=sqrt(k);let rs=(n1*c-n2*ct)/(n1*c+n2*ct);let rp=(n2*c-n1*ct)/(n2*c+n1*ct);
    return Split(refl,normalize(eta*d+(eta*c-ct)*n),clamp((rs*rs+rp*rp)*0.5,0.0,1.0),false);
}
