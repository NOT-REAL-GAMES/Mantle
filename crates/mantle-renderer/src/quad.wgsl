struct Command {
    rect: vec4<f32>, clip: vec4<f32>, color: vec4<f32>, border: vec4<f32>,
    uv: vec4<f32>, params: vec4<f32>,
}
@group(0) @binding(0) var<uniform> viewport: vec4<f32>;
@group(0) @binding(1) var<storage, read> commands: array<Command>;
@group(1) @binding(0) var atlas: texture_2d<f32>;
@group(1) @binding(1) var atlas_sampler: sampler;
struct Vertex {
    @builtin(position) position: vec4<f32>,
    @location(0) document: vec2<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) @interpolate(flat) command: u32,
}
@vertex fn vs(@builtin(vertex_index) index: u32, @builtin(instance_index) instance: u32) -> Vertex {
    let corners = array<vec2<f32>,6>(vec2(0.,0.),vec2(1.,0.),vec2(0.,1.),vec2(0.,1.),vec2(1.,0.),vec2(1.,1.));
    let c = commands[instance];
    let xy = c.rect.xy + corners[index] * c.rect.zw;
    var result: Vertex;
    let p = (xy - viewport.zw) / viewport.xy;
    result.position = vec4(p.x * 2. - 1., 1. - p.y * 2., 0., 1.);
    result.document = xy;
    result.uv = mix(c.uv.xy, c.uv.zw, corners[index]);
    result.command = instance;
    return result;
}
fn linear_color(c: vec4<f32>) -> vec4<f32> {
    let low = c.rgb / 12.92;
    let high = pow((c.rgb + vec3(0.055)) / 1.055, vec3(2.4));
    return vec4(select(high, low, c.rgb <= vec3(0.04045)), c.a);
}
fn rounded_distance(p: vec2<f32>, size: vec2<f32>, radius: f32) -> f32 {
    let r = clamp(radius, 0., min(size.x, size.y) * 0.5);
    let q = abs(p - size * 0.5) - size * 0.5 + vec2(r);
    return length(max(q, vec2(0.))) + min(max(q.x, q.y), 0.) - r;
}
// Uploads are straight-alpha sRGB. Premultiply each decoded linear texel
// before interpolation: filtering straight RGB first darkens transparent edges.
fn premultiplied_texel(position: vec2<i32>) -> vec4<f32> {
    let last = vec2<i32>(textureDimensions(atlas)) - vec2(1);
    let color = textureLoad(atlas, clamp(position, vec2(0), last), 0);
    return vec4(color.rgb * color.a, color.a);
}
fn filtered_premultiplied(uv: vec2<f32>) -> vec4<f32> {
    let position = uv * vec2<f32>(textureDimensions(atlas)) - vec2(0.5);
    let origin = vec2<i32>(floor(position));
    let weight = fract(position);
    let top = mix(premultiplied_texel(origin), premultiplied_texel(origin + vec2(1, 0)), weight.x);
    let bottom = mix(premultiplied_texel(origin + vec2(0, 1)), premultiplied_texel(origin + vec2(1, 1)), weight.x);
    return mix(top, bottom, weight.y);
}
@fragment fn fs(input: Vertex) -> @location(0) vec4<f32> {
    let c = commands[input.command];
    if any(input.document < c.clip.xy) || any(input.document >= c.clip.xy + c.clip.zw) { discard; }
    let distance = rounded_distance(input.document - c.rect.xy, c.rect.zw, c.params.x);
    let aa = max(fwidth(distance), 0.0001);
    let coverage = clamp(0.5 - distance / aa, 0., 1.);
    var color = linear_color(c.color);
    if c.params.z < 0.5 {
        let inner = clamp(0.5 - (distance + c.params.y) / aa, 0., 1.);
        let border = linear_color(c.border);
        let fill_alpha = color.a * inner;
        let border_alpha = border.a * (coverage - inner);
        return vec4(color.rgb * fill_alpha + border.rgb * border_alpha, fill_alpha + border_alpha);
    }
    let sample = textureSample(atlas, atlas_sampler, input.uv);
    if c.params.z < 1.5 {
        color.a *= sample.r;
    } else {
        return filtered_premultiplied(input.uv) * color.a * coverage;
    }
    color.a *= coverage;
    return vec4(color.rgb * color.a, color.a);
}
