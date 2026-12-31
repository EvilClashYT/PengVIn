//! What the graphics card draws of the midnight show: the sky above the bay and everything that glows, into a picture
//! with the window's OpenGL context. It adds its light to what lies under it.

use std::num::NonZeroU32;

use glow::HasContext as _;
use pengvin_gui::slint;

use super::{Colour, Point};

/// The picture is no larger than this on its longer side, and smaller on a card too slow for it.
const LARGEST: f32 = 3840.0;
const SMALLEST: f32 = 1280.0;
/// Quads in one draw: OpenGL ES 2 counts corners in 16 bits.
const QUADS: usize = 16_384;
const FLOATS: usize = 8;

/// The sky above the bay: 0 at the bay to 1 in space, the row the bay's picture starts at, and how far the Earth and the
/// first dawn are up.
pub struct Sky {
    pub time: f32,
    pub rise: f32,
    pub top: f32,
    pub earth: f32,
    pub dawn: f32,
}

/// A point of a path of light: how far the light reaches to each side, and its colour there.
pub struct Joint {
    pub at: Point,
    pub wide: f32,
    pub colour: Colour,
    pub power: f32,
}

/// Soft shapes of light, four corners each: place, place within the shape, colour and kind.
pub struct Sprites {
    corners: Vec<f32>,
    /// The window's height against the 900 px the show is drawn for.
    pub scale: f32,
}

impl Sprites {
    pub fn new(scale: f32) -> Self {
        Self { corners: Vec::new(), scale }
    }

    fn quad(&mut self, at: Point, along: Point, across: Point, colour: Colour, power: f32, kind: f32) {
        for (u, v) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
            self.corners.extend([
                at[0] + along[0] * u + across[0] * v,
                at[1] + along[1] * u + across[1] * v,
                u,
                v,
                colour[0] * power,
                colour[1] * power,
                colour[2] * power,
                kind,
            ]);
        }
    }

    /// A round light that fades outward.
    pub fn glow(&mut self, at: Point, radius: f32, colour: Colour, power: f32) {
        if power > 0.004 {
            self.quad(at, [radius, 0.0], [0.0, radius], colour, power, 0.0);
        }
    }

    /// A star with four points.
    pub fn star(&mut self, at: Point, radius: f32, colour: Colour, power: f32) {
        if power > 0.004 && radius > 0.5 {
            self.quad(at, [radius, 0.0], [0.0, radius], colour, power, 1.0);
        }
    }

    fn stroke(&mut self, from: Point, to: Point, width: f32, colour: Colour, power: f32, kind: f32) {
        if power <= 0.004 {
            return;
        }
        let half = [(from[0] - to[0]) * 0.5, (from[1] - to[1]) * 0.5];
        let long = half[0].hypot(half[1]).max(0.01);
        let width = (width * self.scale).max(1.0);
        let way = [half[0] / long, half[1] / long];
        // Strokes in a row meet end to end: light that overlapped would show as beads.
        self.quad([(from[0] + to[0]) * 0.5, (from[1] + to[1]) * 0.5], half, [-way[1] * width, way[0] * width], colour, power, kind);
    }

    pub fn line(&mut self, from: Point, to: Point, width: f32, colour: Colour, power: f32) {
        self.stroke(from, to, width, colour, power, 2.0);
    }

    /// A small light with a sharp heart.
    pub fn spark(&mut self, at: Point, radius: f32, colour: Colour, power: f32) {
        if power > 0.004 {
            let radius = radius.max(2.5);
            self.quad(at, [radius, 0.0], [0.0, radius], colour, power, 4.0);
        }
    }

    /// A round shape that hides what is behind it by `cover`.
    pub fn disc(&mut self, at: Point, radius: f32, colour: Colour, power: f32, cover: f32) {
        self.quad(at, [radius, 0.0], [0.0, radius], colour, power, 5.0 + 0.99 * cover);
    }

    /// One unbroken line of light along `path`. Neighbours share their corners, so no bend opens a gap.
    pub fn trail(&mut self, path: &[Joint]) {
        let way = |a: Point, b: Point| {
            let (x, y) = (b[0] - a[0], b[1] - a[1]);
            let long = x.hypot(y);
            (long > 0.001).then(|| [x / long, y / long])
        };
        let last = path.len().saturating_sub(1);
        let mut before: Option<[[f32; FLOATS]; 2]> = None;
        for (i, joint) in path.iter().enumerate() {
            let into = if i > 0 { way(path[i - 1].at, joint.at) } else { None };
            let on = if i < last { way(joint.at, path[i + 1].at) } else { None };
            let Some((a, b)) = into.or(on).zip(on.or(into)) else { continue };
            let middle = [a[0] + b[0], a[1] + b[1]];
            let long = middle[0].hypot(middle[1]);
            let middle = if long > 0.2 { [middle[0] / long, middle[1] / long] } else { b };
            // Wider through a bend, up to a limit where it turns back on itself.
            let wide = joint.wide / (middle[0] * b[0] + middle[1] * b[1]).max(0.6);
            let u = i as f32 / last.max(1) as f32 * 2.0 - 1.0;
            let corner = |v: f32| {
                let [r, g, b] = joint.colour.map(|part| part * joint.power);
                [joint.at[0] - middle[1] * wide * v, joint.at[1] + middle[0] * wide * v, u, v, r, g, b, 2.0]
            };
            let here = [corner(-1.0), corner(1.0)];
            if let Some([left, right]) = before {
                for corner in [left, here[0], here[1], right] {
                    self.corners.extend(corner);
                }
            }
            before = Some(here);
        }
    }

    /// Brightest at `head`, gone at `tail`.
    pub fn streak(&mut self, head: Point, tail: Point, width: f32, colour: Colour, power: f32) {
        self.stroke(head, tail, width, colour, power, 3.0);
    }
}

const SPRITE_VERTEX: &str = "
attribute vec2 place; attribute vec2 within; attribute vec4 paint;
uniform vec2 size;
varying vec2 at; varying vec4 colour;
void main() { at = within; colour = paint; gl_Position = vec4(place / size * 2.0 - 1.0, 0.0, 1.0); }
";

const SPRITE_FRAGMENT: &str = "
varying vec2 at; varying vec4 colour;
void main() {
    float light, cover = 0.0;
    vec3 paint = colour.rgb;
    float a = abs(at.y), u = at.x * 0.5 + 0.5;
    if (colour.a < 0.5) {
        float near = max(0.0, 1.0 - dot(at, at));
        light = near * near * near;
    } else if (colour.a < 1.5) {
        vec2 off = abs(at);
        vec2 ray = max(vec2(0.0), 1.0 - off);
        light = ray.x * ray.x * exp(-off.y * 26.0) + ray.y * ray.y * exp(-off.x * 26.0) + 0.7 * exp(-dot(at, at) * 26.0);
    } else if (colour.a < 3.5) {
        float side = max(0.0, 1.0 - at.y * at.y);
        light = side * side;
        if (colour.a > 2.5) { light *= u * u; }
    } else if (colour.a < 4.5) {
        float far = dot(at, at), near = max(0.0, 1.0 - far);
        light = 1.5 * exp(-far * 22.0) + 0.2 * near * near;
    } else {
        cover = fract(colour.a) * (1.0 - smoothstep(0.86, 1.0, length(at)));
        light = cover * (0.75 + 0.25 * at.y);
    }
    // At half its strength, so light upon light has room to grow. Light alone covers nothing.
    gl_FragColor = vec4(paint * light * 0.5, cover);
}
";

const SKY_VERTEX: &str = "
attribute vec2 place;
varying vec2 at;
void main() { at = place * 0.5 + 0.5; gl_Position = vec4(place, 0.0, 1.0); }
";

const SKY_FRAGMENT: &str = "
varying vec2 at;
uniform vec2 size;
uniform float time, rise, top, earth, dawn;

float scatter(vec2 p) { p = fract(p * vec2(0.1031, 0.1137)); p += dot(p, p.yx + 33.33); return fract((p.x + p.y) * p.x); }
float soft(vec2 p) {
    vec2 i = floor(p), f = fract(p);
    f = f * f * (3.0 - 2.0 * f);
    return mix(mix(scatter(i), scatter(i + vec2(1.0, 0.0)), f.x), mix(scatter(i + vec2(0.0, 1.0)), scatter(i + 1.0), f.x), f.y);
}
float cloud(vec2 p) {
    float sum = 0.0, part = 0.5;
    for (int i = 0; i < 5; i++) { sum += part * soft(p); p = p * 2.03 + 17.1; part *= 0.5; }
    return sum;
}
float stars(vec2 p, float cells, float seed) {
    vec2 q = p * cells, cell = floor(q);
    float pick = scatter(cell + seed);
    vec2 middle = vec2(scatter(cell + seed + 7.7), scatter(cell + seed + 3.1)) * 0.6 + 0.2;
    float far = length(fract(q) - middle) * size.y / cells;
    float blink = 0.65 + 0.35 * sin(time * (0.8 + 2.4 * pick) + pick * 60.0);
    return step(0.62, pick) * blink * (exp(-far * far * 0.9) + 0.22 * exp(-far * 0.55)) * (0.35 + 0.65 * scatter(cell + seed + 1.3));
}

void main() {
    vec2 px = at * size;
    vec2 p = (px - vec2(size.x * 0.5, 0.0)) / size.y;
    float edge = top + size.y * 0.2;
    float cover = smoothstep(edge, edge - size.y * 0.75, px.y) * smoothstep(0.0, 0.12, rise);
    if (cover <= 0.001) { gl_FragColor = vec4(0.0); return; }

    // The stars drift by as the camera climbs.
    vec2 far = p + vec2(0.0, -rise * 0.9);
    vec3 light = mix(vec3(0.016, 0.071, 0.169), vec3(0.004, 0.012, 0.045), smoothstep(0.1, 0.9, rise));
    float band = cloud(far * vec2(1.3, 2.1) + vec2(3.0, time * 0.006));
    float veil = cloud(far * 3.1 + 9.0);
    light += (vec3(0.09, 0.12, 0.34) * smoothstep(0.42, 0.85, band) + vec3(0.2, 0.07, 0.26) * smoothstep(0.5, 0.95, veil) * band) * rise * 0.75;
    float shown = 1.0 - dawn * (0.35 + 0.4 * smoothstep(0.2, 0.9, p.y));
    light += (vec3(0.8, 0.88, 1.0) * stars(far, 24.0, 1.0) + vec3(1.0, 0.86, 0.62) * stars(far, 13.0, 40.0) * 1.3 + vec3(0.7, 0.8, 1.0) * stars(far, 46.0, 80.0) * 0.55) * shown;

    if (earth > 0.0) {
        float round = 2.3;
        vec2 middle = vec2(0.0, 0.815 + round + (1.0 - earth) * 0.5);
        float high = length(p - middle) - round;
        float lon = atan(p.x, middle.y - p.y);
        float toward = exp(-lon * lon * 14.0);
        vec3 air = mix(vec3(0.16, 0.45, 1.0), vec3(1.0, 0.62, 0.25), dawn * toward);
        if (high < 0.0) {
            // Down the globe: rows close up towards the rim.
            float deep = sqrt(-high * 2.0);
            vec2 map = vec2(lon * 5.0 / (0.55 + deep * 0.5) + time * 0.012, deep * 3.4 - time * 0.006);
            float land = smoothstep(0.47, 0.6, cloud(map * 1.5 + 4.0));
            vec3 ground = mix(vec3(0.008, 0.03, 0.085), vec3(0.016, 0.045, 0.095), land);
            float towns = smoothstep(0.5, 0.78, cloud(map * 4.5 + 31.0)) * land;
            float lamp = pow(soft(map * 62.0), 5.0) * 2.2 + pow(soft(map * 27.0 + 5.0), 6.0) * 1.8;
            ground += vec3(1.0, 0.7, 0.32) * towns * lamp * smoothstep(0.0, 0.05, -high);
            float mist = smoothstep(0.5, 0.9, cloud(map * vec2(2.2, 3.4) + vec2(time * 0.02, 60.0)));
            ground += vec3(0.05, 0.09, 0.17) * mist;
            ground += air * (0.75 * exp(high * 60.0) + 0.2 * exp(high * 13.0)) * (0.55 + 0.9 * dawn * toward);
            light = ground;
        } else {
            light += air * (0.8 * exp(-high * 75.0) + 0.3 * exp(-high * 17.0)) * (0.6 + 1.1 * dawn * toward) * earth;
            // A thin bright band where the air ends.
            light += mix(vec3(0.41, 0.8, 1.0), vec3(1.0, 0.8, 0.5), dawn * toward) * 0.13 * exp(-pow((high - 0.011) * 190.0, 2.0)) * earth;
            // Northern lights stand on the air's edge and pale before the sun.
            float sway = lon * 9.0 + 0.7 * sin(lon * 7.0 + time * 0.35) + 0.35 * sin(lon * 17.0 - time * 0.5);
            float curtain = pow(0.5 + 0.5 * sin(sway * 2.0 + cloud(vec2(sway, time * 0.12)) * 6.0), 2.0);
            float rays = 0.45 + 0.55 * soft(vec2(lon * 190.0 + sin(time * 0.4) * 3.0, time * 0.5));
            float body = smoothstep(0.012, 0.05, high) * exp(-high * 9.5) * curtain * rays;
            vec3 hue = mix(vec3(0.12, 0.95, 0.6), vec3(0.45, 0.3, 1.0), smoothstep(0.04, 0.24, high));
            light += hue * body * 0.75 * earth * (1.0 - 0.75 * dawn * toward);
        }
        // The first dawn of the year comes over the rim.
        vec2 sun = p - vec2(0.0, middle.y - round + 0.012 * (1.0 - dawn));
        float reach = length(sun);
        float above = high < 0.0 ? 0.35 : 1.0;
        light += dawn * earth * (vec3(1.0, 0.94, 0.8) * exp(-reach * reach * 2600.0) * 2.0 * above
            + vec3(1.0, 0.7, 0.32) * exp(-reach * 11.0) * 0.95 * above
            + vec3(1.0, 0.5, 0.2) * exp(-reach * 3.4) * 0.3 * above
            + vec3(1.0, 0.86, 0.6) * exp(-abs(high) * 260.0) * exp(-abs(sun.x) * 3.2) * 1.1);
    }
    // Hides the steps between dark shades.
    light += (scatter(px + fract(time)) - 0.5) / 255.0;
    gl_FragColor = vec4(clamp(light, 0.0, 2.0) * 0.5 * cover, cover);
}
";

/// Turns the gathered light into a picture the interface can lay over the bay: as opaque as it is bright. Light beyond
/// what a colour can hold turns white.
const PICTURE_FRAGMENT: &str = "
varying vec2 at;
uniform sampler2D gathered;
void main() {
    vec4 all = texture2D(gathered, at);
    vec3 light = all.rgb * 2.0;
    vec3 beyond = max(light - 1.0, 0.0);
    light += (beyond.r + beyond.g + beyond.b) * 0.16;
    // Bright light nears its limit slowly, so what glows keeps its shape.
    light = mix(light, 0.7 + 0.3 * (1.0 - exp((0.7 - light) / 0.3)), step(0.7, light));
    float cover = max(all.a, max(light.r, max(light.g, light.b)));
    gl_FragColor = vec4(light / max(cover, 0.004), cover);
}
";

pub struct Light {
    gl: glow::Context,
    sprites: glow::Program,
    sky: glow::Program,
    finish: glow::Program,
    corners: glow::Buffer,
    order: glow::Buffer,
    /// The triangle that covers the picture.
    whole: glow::Buffer,
    arrays: Option<glow::VertexArray>,
    target: glow::Framebuffer,
    /// Where the light gathers, and the finished picture.
    pictures: Option<([glow::Texture; 2], u32, u32)>,
    /// Whether light gathers in finer steps than a screen shows, and beyond what it can.
    fine: bool,
    largest: f32,
    last: Option<std::time::Instant>,
    /// The usual time between frames, in seconds.
    pace: f32,
    frames: u32,
}

fn context(api: &slint::GraphicsAPI<'_>) -> Option<glow::Context> {
    let slint::GraphicsAPI::NativeOpenGL { get_proc_address } = api else { return None };
    // SAFETY: the window's context is current while it notifies of rendering, and these are its own functions.
    Some(unsafe { glow::Context::from_loader_function_cstr(|name| get_proc_address(name)) })
}

/// # Safety
/// `gl`'s context is current.
unsafe fn program(gl: &glow::Context, vertex: &str, fragment: &str, places: &[&str]) -> Result<glow::Program, String> {
    let head = if gl.version().is_embedded { "#version 100\nprecision highp float;\n" } else { "#version 120\n" };
    // SAFETY: the caller's.
    unsafe {
        let program = gl.create_program()?;
        let mut parts = Vec::new();
        for (kind, text) in [(glow::VERTEX_SHADER, vertex), (glow::FRAGMENT_SHADER, fragment)] {
            let part = gl.create_shader(kind)?;
            gl.shader_source(part, &format!("{head}{text}"));
            gl.compile_shader(part);
            gl.attach_shader(program, part);
            parts.push(part);
        }
        for (i, name) in places.iter().enumerate() {
            gl.bind_attrib_location(program, i as u32, name);
        }
        gl.link_program(program);
        let failed = (!gl.get_program_link_status(program)).then(|| {
            let logs: Vec<String> = parts.iter().map(|&part| gl.get_shader_info_log(part)).collect();
            format!("{} {}", logs.join(" "), gl.get_program_info_log(program))
        });
        for part in parts {
            gl.detach_shader(program, part);
            gl.delete_shader(part);
        }
        match failed {
            Some(why) => {
                gl.delete_program(program);
                Err(why)
            }
            None => Ok(program),
        }
    }
}

fn bytes<T: Copy>(values: &[T]) -> &[u8] {
    // SAFETY: plain numbers, read as the bytes they are made of.
    unsafe { std::slice::from_raw_parts(values.as_ptr().cast(), std::mem::size_of_val(values)) }
}

impl Light {
    pub fn new(api: &slint::GraphicsAPI<'_>) -> Result<Self, String> {
        let gl = context(api).ok_or("the window does not draw with OpenGL")?;
        // SAFETY: the context is current, as in `context`.
        unsafe {
            let mut programs = Vec::new();
            for (vertex, fragment, places) in
                [(SPRITE_VERTEX, SPRITE_FRAGMENT, &["place", "within", "paint"][..]), (SKY_VERTEX, SKY_FRAGMENT, &["place"]), (SKY_VERTEX, PICTURE_FRAGMENT, &["place"])]
            {
                match program(&gl, vertex, fragment, places) {
                    Ok(made) => programs.push(made),
                    Err(why) => {
                        for made in programs {
                            gl.delete_program(made);
                        }
                        return Err(why);
                    }
                }
            }
            let (sprites, sky, finish) = (programs[0], programs[1], programs[2]);
            let fine = gl.version().major >= 3
                && (!gl.version().is_embedded || ["GL_EXT_color_buffer_float", "GL_EXT_color_buffer_half_float"].iter().any(|name| gl.supported_extensions().contains(*name)));
            let arrays = if gl.version().major >= 3 { gl.create_vertex_array().ok() } else { None };
            let (corners, order, whole, target) = (gl.create_buffer()?, gl.create_buffer()?, gl.create_buffer()?, gl.create_framebuffer()?);
            let turns: Vec<u16> = (0..QUADS).flat_map(|i| [0, 1, 2, 0, 2, 3].map(|corner| (i * 4 + corner) as u16)).collect();
            if arrays.is_some() {
                gl.bind_vertex_array(arrays);
            }
            gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(order));
            gl.buffer_data_u8_slice(glow::ELEMENT_ARRAY_BUFFER, bytes(&turns), glow::STATIC_DRAW);
            gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, None);
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(whole));
            gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, bytes(&[-1.0f32, -1.0, 3.0, -1.0, -1.0, 3.0]), glow::STATIC_DRAW);
            gl.bind_buffer(glow::ARRAY_BUFFER, None);
            if arrays.is_some() {
                gl.bind_vertex_array(None);
            }
            Ok(Self { gl, sprites, sky, finish, corners, order, whole, arrays, target, pictures: None, fine, largest: LARGEST, last: None, pace: 0.0, frames: 0 })
        }
    }

    /// Draws a picture for a window of `pixels`, which is `space` wide and high in the sprites' own measure.
    pub fn draw(&mut self, sky: &Sky, sprites: &Sprites, pixels: (u32, u32), space: (f32, f32)) -> Option<slint::Image> {
        let longest = pixels.0.max(pixels.1) as f32;
        self.keep_pace(longest);
        let shrink = (self.largest / longest).min(1.0);
        let (width, height) = (((pixels.0 as f32 * shrink) as u32).max(1), ((pixels.1 as f32 * shrink) as u32).max(1));
        let gl = &self.gl;
        // SAFETY: the window's context is current while it notifies of rendering. What Slint relies on is put back.
        unsafe {
            let screen = gl.get_parameter_framebuffer(glow::FRAMEBUFFER_BINDING);
            let mut view = [0; 4];
            gl.get_parameter_i32_slice(glow::VIEWPORT, &mut view);
            gl.active_texture(glow::TEXTURE0);
            if self.pictures.is_none_or(|(_, w, h)| (w, h) != (width, height)) {
                if let Some((old, ..)) = self.pictures.take() {
                    for texture in old {
                        gl.delete_texture(texture);
                    }
                }
                let texture = |fine: bool| {
                    let texture = gl.create_texture().ok()?;
                    gl.bind_texture(glow::TEXTURE_2D, Some(texture));
                    let (kept, part) = if fine { (glow::RGBA16F, glow::HALF_FLOAT) } else { (glow::RGBA, glow::UNSIGNED_BYTE) };
                    gl.tex_image_2d(glow::TEXTURE_2D, 0, kept as i32, width as i32, height as i32, 0, glow::RGBA, part, glow::PixelUnpackData::Slice(None));
                    for (name, value) in [
                        (glow::TEXTURE_MIN_FILTER, glow::LINEAR),
                        (glow::TEXTURE_MAG_FILTER, glow::LINEAR),
                        (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE),
                        (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE),
                    ] {
                        gl.tex_parameter_i32(glow::TEXTURE_2D, name, value as i32);
                    }
                    Some(texture)
                };
                let gathered = texture(self.fine)?;
                let Some(finished) = texture(false) else {
                    gl.delete_texture(gathered);
                    return None;
                };
                self.pictures = Some(([gathered, finished], width, height));
            }
            let ([gathered, texture], ..) = self.pictures?;
            gl.bind_texture(glow::TEXTURE_2D, None);
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(self.target));
            gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(gathered), 0);
            let whole = gl.check_framebuffer_status(glow::FRAMEBUFFER) == glow::FRAMEBUFFER_COMPLETE;
            if whole {
                gl.viewport(0, 0, width as i32, height as i32);
                for off in [glow::SCISSOR_TEST, glow::STENCIL_TEST, glow::DEPTH_TEST, glow::CULL_FACE, glow::BLEND] {
                    gl.disable(off);
                }
                gl.color_mask(true, true, true, true);
                gl.clear_color(0.0, 0.0, 0.0, 0.0);
                gl.clear(glow::COLOR_BUFFER_BIT);
                if self.arrays.is_some() {
                    gl.bind_vertex_array(self.arrays);
                }
                if sky.rise > 0.0 {
                    self.draw_sky(sky, space);
                }
                self.draw_sprites(sprites, space);
                gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(texture), 0);
                gl.disable(glow::BLEND);
                gl.use_program(Some(self.finish));
                gl.bind_texture(glow::TEXTURE_2D, Some(gathered));
                gl.uniform_1_i32(gl.get_uniform_location(self.finish, "gathered").as_ref(), 0);
                self.cover();
                gl.bind_texture(glow::TEXTURE_2D, None);
                if self.arrays.is_some() {
                    gl.bind_vertex_array(None);
                }
                gl.use_program(None);
            }
            gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, None, 0);
            gl.bind_framebuffer(glow::FRAMEBUFFER, screen);
            gl.viewport(view[0], view[1], view[2], view[3]);
            // SAFETY: the texture lives until the picture is replaced or this is destroyed, after the image is let go.
            whole.then(|| slint::BorrowedOpenGLTextureBuilder::new_gl_2d_rgba_texture(NonZeroU32::from(texture.0), [width, height].into()).build())
        }
    }

    /// # Safety
    /// The context is current and draws into the picture.
    unsafe fn draw_sky(&self, sky: &Sky, (width, height): (f32, f32)) {
        let gl = &self.gl;
        // SAFETY: the caller's.
        unsafe {
            gl.use_program(Some(self.sky));
            let at = |name| gl.get_uniform_location(self.sky, name);
            gl.uniform_2_f32(at("size").as_ref(), width, height);
            for (name, value) in [("time", sky.time), ("rise", sky.rise), ("top", sky.top), ("earth", sky.earth), ("dawn", sky.dawn)] {
                gl.uniform_1_f32(at(name).as_ref(), value);
            }
            self.cover();
        }
    }

    /// Runs the program in use over the whole picture.
    ///
    /// # Safety
    /// The context is current and draws into the picture.
    unsafe fn cover(&self) {
        let gl = &self.gl;
        // SAFETY: the caller's.
        unsafe {
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.whole));
            gl.enable_vertex_attrib_array(0);
            gl.vertex_attrib_pointer_f32(0, 2, glow::FLOAT, false, 0, 0);
            gl.draw_arrays(glow::TRIANGLES, 0, 3);
            gl.disable_vertex_attrib_array(0);
            gl.bind_buffer(glow::ARRAY_BUFFER, None);
        }
    }

    /// # Safety
    /// The context is current and draws into the picture.
    unsafe fn draw_sprites(&self, sprites: &Sprites, (width, height): (f32, f32)) {
        let gl = &self.gl;
        // SAFETY: the caller's.
        unsafe {
            gl.use_program(Some(self.sprites));
            gl.uniform_2_f32(gl.get_uniform_location(self.sprites, "size").as_ref(), width, height);
            gl.enable(glow::BLEND);
            gl.blend_func(glow::ONE, glow::ONE_MINUS_SRC_ALPHA);
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.corners));
            gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(self.order));
            for (i, (count, from)) in [(2, 0), (2, 2), (4, 4)].into_iter().enumerate() {
                gl.enable_vertex_attrib_array(i as u32);
                gl.vertex_attrib_pointer_f32(i as u32, count, glow::FLOAT, false, FLOATS as i32 * 4, from * 4);
            }
            for part in sprites.corners.chunks(QUADS * 4 * FLOATS) {
                gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, bytes(part), glow::STREAM_DRAW);
                gl.draw_elements(glow::TRIANGLES, (part.len() / (4 * FLOATS) * 6) as i32, glow::UNSIGNED_SHORT, 0);
            }
            for i in 0..3 {
                gl.disable_vertex_attrib_array(i);
            }
            gl.bind_buffer(glow::ARRAY_BUFFER, None);
            gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, None);
        }
    }

    /// Makes the picture smaller on a card that falls behind.
    fn keep_pace(&mut self, longest: f32) {
        let now = std::time::Instant::now();
        if let Some(last) = self.last.replace(now) {
            let took = (now - last).as_secs_f32().min(0.06);
            self.frames += 1;
            self.pace += (took - self.pace) * 0.08;
            if self.frames > 90 && self.pace > 0.03 && self.largest > SMALLEST {
                self.largest = (longest.min(self.largest) * 0.8).max(SMALLEST);
                self.frames = 0;
            }
        }
    }

    /// Gives back what the show used. The interface no longer shows the picture.
    pub fn destroy(self, _: &slint::GraphicsAPI<'_>) {
        // SAFETY: the window's context is current while it notifies of rendering.
        unsafe {
            let gl = &self.gl;
            for program in [self.sprites, self.sky, self.finish] {
                gl.delete_program(program);
            }
            for buffer in [self.corners, self.order, self.whole] {
                gl.delete_buffer(buffer);
            }
            if let Some(arrays) = self.arrays {
                gl.delete_vertex_array(arrays);
            }
            gl.delete_framebuffer(self.target);
            if let Some((textures, ..)) = self.pictures {
                for texture in textures {
                    gl.delete_texture(texture);
                }
            }
        }
    }
}
