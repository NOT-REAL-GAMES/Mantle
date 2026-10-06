struct Command {
    rect: vec4<f32>, clip: vec4<f32>, color: vec4<f32>, border: vec4<f32>,
    uv: vec4<f32>, params: vec4<f32>,
}
@group(0) @binding(0) var<uniform> viewport: vec4<f32>;
@group(0) @binding(1) var<storage, read> commands: array<Command>;
@group(1) @binding(0) var atlas: texture_2d<f32>;
@group(1) @binding(1) var atlas_sampler: sampler;
@group(2) @binding(0) var<storage, read> outline: array<vec4<f32>>;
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
fn crossing(edge: vec4<f32>, point: vec2<f32>) -> i32 {
    let side = (edge.z - edge.x) * (point.y - edge.y) - (point.x - edge.x) * (edge.w - edge.y);
    if edge.y <= point.y && edge.w > point.y && side > 0. { return 1; }
    if edge.y > point.y && edge.w <= point.y && side < 0. { return -1; }
    return 0;
}
fn band_range(point: vec2<f32>, pixel_height: f32) -> vec3<u32> {
    let header = outline[0];
    if pixel_height > header.y { return vec3(0u, u32(header.z), 0u); }
    let band = u32(clamp(floor((point.y - header.x) / header.y), 0., 31.));
    let range = outline[1u + band];
    return vec3(u32(range.x), u32(range.y), u32(header.w));
}
fn band_edge(range: vec3<u32>, index: u32) -> vec4<f32> {
    var edge_index = index;
    if range.z != 0u {
        let packed = range.x + index;
        edge_index = u32(outline[range.z + packed / 4u][packed % 4u]);
    }
    return outline[33u + edge_index];
}
fn winding_at(point: vec2<f32>) -> i32 {
    var winding = 0;
    let range = band_range(point, 0.);
    for (var index = 0u; index < range.y; index += 1u) {
        winding += crossing(band_edge(range, index), point);
    }
    return winding;
}
fn outline_coverage(point: vec2<f32>, pixel_size: vec2<f32>) -> f32 {
    var winding = 0;
    var nearest = 100000000.;
    let range = band_range(point, pixel_size.y);
    for (var index = 0u; index < range.y; index += 1u) {
        let edge = band_edge(range, index);
        winding += crossing(edge, point);
        let a = (edge.xy - point) / pixel_size;
        let d = (edge.zw - edge.xy) / pixel_size;
        let squared = dot(d, d);
        if squared > 0.0000001 {
            let projection = a + d * clamp(-dot(a, d) / squared, 0., 1.);
            nearest = min(nearest, dot(projection, projection));
        }
    }
    // A pixel whose square cannot touch an edge is wholly inside or outside.
    // Only boundary pixels need the 4x4 coverage samples. Winding tests preserve
    // counters and overlapping same-winding contours without internal seams.
    if nearest > 0.5 { return select(0., 1., winding != 0); }
    var covered = 0.;
    for (var y = 0u; y < 4u; y += 1u) {
        for (var x = 0u; x < 4u; x += 1u) {
            let offset = (vec2(f32(x), f32(y)) + vec2(0.5)) * 0.25 - vec2(0.5);
            covered += select(0., 1., winding_at(point + offset * pixel_size) != 0);
        }
    }
    return covered / 16.;
}
@fragment fn fs(input: Vertex) -> @location(0) vec4<f32> {
    let c = commands[input.command];
    if any(input.document < c.clip.xy) || any(input.document >= c.clip.xy + c.clip.zw) { discard; }
    let pixel_size = max(fwidth(input.uv), vec2(0.000001));
    if c.params.z > 2.5 {
        let fill = linear_color(c.color);
        let alpha = fill.a * outline_coverage(input.uv, pixel_size);
        return vec4(fill.rgb * alpha, alpha);
    }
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
    let sample = textureSampleLevel(atlas, atlas_sampler, input.uv, 0.);
    if c.params.z < 1.5 {
        color.a *= sample.r;
    } else {
        return filtered_premultiplied(input.uv) * color.a * coverage;
    }
    color.a *= coverage;
    return vec4(color.rgb * color.a, color.a);
}
