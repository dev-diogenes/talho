//! Desenho 3D. Cada malha vai à placa uma vez, com vértices compartilhados; a cor de cada
//! triângulo fica num vetor à parte, então pintar não reenvia a geometria.

use eframe::glow::{self, HasContext};
use glam::{Mat4, Vec3};
use std::collections::HashMap;
use std::ops::Range;

const VERT: &str = r#"#version 330 core
layout(location = 0) in vec3 pos;
uniform mat4 vp;
uniform vec3 desloca;
out vec3 mundo;
void main() {
    mundo = pos + desloca;
    gl_Position = vp * vec4(mundo, 1.0);
}"#;

const FRAG: &str = r#"#version 330 core
in vec3 mundo;
out vec4 saida;
uniform samplerBuffer cores;
uniform int por_triangulo;
uniform int primeiro;
uniform int alerta;
uniform vec3 desloca;
uniform vec3 cor;
uniform vec3 olho;
uniform vec3 cima;
uniform vec4 pincel;
uniform vec4 plano;
void main() {
    vec3 n = normalize(cross(dFdx(mundo), dFdy(mundo)));
    vec3 v = normalize(olho - mundo);
    if (dot(n, v) < 0.0) n = -n;
    vec3 c = por_triangulo == 1 ? texelFetch(cores, primeiro + gl_PrimitiveID).rgb : cor;
    vec3 lado = normalize(cross(cima, v));
    vec3 l1 = normalize(v + cima * 0.7 - lado * 0.5);
    vec3 l2 = normalize(v * 0.4 - cima * 0.3 + lado);
    float luz = 0.34 + 0.58 * max(dot(n, l1), 0.0) + 0.16 * max(dot(n, l2), 0.0);
    float brilho = pow(max(dot(n, normalize(l1 + v)), 0.0), 36.0) * 0.10;
    c = c * luz + brilho;
    if (!gl_FrontFacing) c = alerta == 1 ? mix(c, vec3(0.55, 0.12, 0.12), 0.65) : c * 0.62;
    if (pincel.w > 0.0) {
        float d = distance(mundo - desloca, pincel.xyz) / pincel.w;
        float w = fwidth(d) * 1.2;
        c = mix(c, vec3(1.0), 0.85 * (1.0 - smoothstep(w, w * 2.0, abs(d - 1.0))));
    }
    if (dot(plano.xyz, plano.xyz) > 0.0) {
        float s = dot(mundo - desloca, plano.xyz) - plano.w;
        float w = fwidth(s) * 1.3;
        if (s > 0.0) c = mix(c, vec3(1.0, 0.78, 0.55), 0.28);
        c = mix(vec3(0.69, 0.20, 0.06), c, smoothstep(w, w * 1.8, abs(s)));
    }
    saida = vec4(c, 1.0);
}"#;

// Linhas com largura em pixels: cada segmento vira um retângulo virado para a tela.
const GEOM_LINHA: &str = r#"#version 330 core
layout(lines) in;
layout(triangle_strip, max_vertices = 4) out;
uniform vec2 tela;
uniform float largura;
void main() {
    vec4 a = gl_in[0].gl_Position, b = gl_in[1].gl_Position;
    if (a.w <= 0.0 || b.w <= 0.0) return;
    vec2 pa = a.xy / a.w * tela, pb = b.xy / b.w * tela;
    vec2 d = pb - pa;
    float l = length(d);
    d = l > 1e-5 ? d / l : vec2(1.0, 0.0);
    vec2 n = vec2(-d.y, d.x) * largura, e = d * largura * 0.6;
    float za = a.z / a.w - 9e-5, zb = b.z / b.w - 9e-5;
    gl_Position = vec4((pa - e + n) / tela, za, 1.0); EmitVertex();
    gl_Position = vec4((pa - e - n) / tela, za, 1.0); EmitVertex();
    gl_Position = vec4((pb + e + n) / tela, zb, 1.0); EmitVertex();
    gl_Position = vec4((pb + e - n) / tela, zb, 1.0); EmitVertex();
    EndPrimitive();
}"#;

const FRAG_LISO: &str = r#"#version 330 core
out vec4 saida;
uniform vec4 cor;
void main() { saida = vec4(cor.rgb * cor.a, cor.a); }"#;

struct Programa {
    id: glow::Program,
    u: HashMap<&'static str, glow::UniformLocation>,
}

impl Programa {
    fn novo(gl: &glow::Context, fontes: &[(u32, &str)], nomes: &[&'static str]) -> Result<Self, String> {
        unsafe {
            let id = gl.create_program()?;
            for (tipo, fonte) in fontes {
                let s = gl.create_shader(*tipo)?;
                gl.shader_source(s, fonte);
                gl.compile_shader(s);
                if !gl.get_shader_compile_status(s) {
                    return Err(gl.get_shader_info_log(s));
                }
                gl.attach_shader(id, s);
                gl.delete_shader(s);
            }
            gl.link_program(id);
            if !gl.get_program_link_status(id) {
                return Err(gl.get_program_info_log(id));
            }
            let u = nomes.iter().filter_map(|n| Some((*n, gl.get_uniform_location(id, n)?))).collect();
            Ok(Programa { id, u })
        }
    }
    fn em(&self, n: &str) -> Option<&glow::UniformLocation> {
        self.u.get(n)
    }
}

pub struct Pintor {
    solido: Programa,
    linha: Programa,
    liso: Programa,
    folha: (glow::VertexArray, glow::Buffer),
}

pub struct Cena {
    pub vp: Mat4,
    pub olho: Vec3,
    pub cima: Vec3,
    /// Centro e raio do pincel (raio 0 = sem pincel).
    pub pincel: [f32; 4],
}

/// Uma malha na placa: vértices, triângulos e linhas.
pub struct MalhaGpu {
    vbo: glow::Buffer,
    tri: (glow::VertexArray, glow::Buffer),
    lin: (glow::VertexArray, glow::Buffer),
    cores: Option<(glow::Buffer, glow::Texture)>,
}

fn bytes<T: Copy>(x: &[T]) -> &[u8] {
    // SAFETY: só é usada com Vec3, [u32; 3], [u32; 2] e [u8; 4], que não têm bytes de preenchimento.
    unsafe { std::slice::from_raw_parts(x.as_ptr().cast(), std::mem::size_of_val(x)) }
}

impl Pintor {
    pub fn novo(gl: &glow::Context) -> Result<Self, String> {
        let (v, g, f) = (glow::VERTEX_SHADER, glow::GEOMETRY_SHADER, glow::FRAGMENT_SHADER);
        let folha = unsafe {
            let (vao, vbo) = (gl.create_vertex_array()?, gl.create_buffer()?);
            gl.bind_vertex_array(Some(vao));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
            gl.enable_vertex_attrib_array(0);
            gl.vertex_attrib_pointer_f32(0, 3, glow::FLOAT, false, 12, 0);
            gl.bind_vertex_array(None);
            (vao, vbo)
        };
        Ok(Pintor {
            solido: Programa::novo(
                gl,
                &[(v, VERT), (f, FRAG)],
                &["vp", "desloca", "cores", "por_triangulo", "primeiro", "alerta", "cor", "olho", "cima", "pincel", "plano"],
            )?,
            linha: Programa::novo(gl, &[(v, VERT), (g, GEOM_LINHA), (f, FRAG_LISO)], &["vp", "desloca", "tela", "largura", "cor"])?,
            liso: Programa::novo(gl, &[(v, VERT), (f, FRAG_LISO)], &["vp", "desloca", "cor"])?,
            folha,
        })
    }

    /// Prepara o quadro: limpa a profundidade da área e envia a câmera. `tela` é o tamanho
    /// da área em pixels.
    pub fn iniciar(&self, gl: &glow::Context, c: &Cena, tela: [f32; 2]) {
        unsafe {
            gl.disable(glow::BLEND);
            gl.disable(glow::CULL_FACE);
            gl.enable(glow::DEPTH_TEST);
            gl.depth_func(glow::LESS);
            gl.depth_mask(true);
            gl.clear_depth_f32(1.0);
            gl.clear(glow::DEPTH_BUFFER_BIT);
            for p in [&self.linha, &self.liso, &self.solido] {
                gl.use_program(Some(p.id));
                gl.uniform_matrix_4_f32_slice(p.em("vp"), false, &c.vp.to_cols_array());
            }
            let p = &self.solido;
            gl.uniform_3_f32_slice(p.em("olho"), &c.olho.to_array());
            gl.uniform_3_f32_slice(p.em("cima"), &c.cima.to_array());
            gl.uniform_4_f32_slice(p.em("pincel"), &c.pincel);
            gl.uniform_1_i32(p.em("cores"), 0);
            gl.use_program(Some(self.linha.id));
            gl.uniform_2_f32(self.linha.em("tela"), tela[0] * 0.5, tela[1] * 0.5);
        }
    }

    /// Desenha os triângulos da faixa. Sem `cor`, usa a cor de cada triângulo. `alerta` pinta
    /// o avesso de vermelho (peça virada ou aberta). `plano` é o corte em edição: normal e
    /// distância, com normal zero quando não há.
    #[allow(clippy::too_many_arguments)]
    pub fn solido(&self, gl: &glow::Context, m: &MalhaGpu, faixa: &Range<u32>, desloca: Vec3, cor: Option<[u8; 3]>, alerta: bool, plano: [f32; 4]) {
        unsafe {
            let p = &self.solido;
            gl.use_program(Some(p.id));
            gl.uniform_3_f32_slice(p.em("desloca"), &desloca.to_array());
            gl.uniform_3_f32_slice(p.em("cor"), &cor.unwrap_or_default().map(|c| c as f32 / 255.0));
            gl.uniform_4_f32_slice(p.em("plano"), &plano);
            gl.uniform_1_i32(p.em("alerta"), alerta as i32);
            gl.uniform_1_i32(p.em("primeiro"), faixa.start as i32);
            gl.uniform_1_i32(p.em("por_triangulo"), (cor.is_none() && m.cores.is_some()) as i32);
            if let Some((_, tex)) = m.cores {
                gl.active_texture(glow::TEXTURE0);
                gl.bind_texture(glow::TEXTURE_BUFFER, Some(tex));
            }
            gl.bind_vertex_array(Some(m.tri.0));
            gl.draw_elements(glow::TRIANGLES, faixa.len() as i32 * 3, glow::UNSIGNED_INT, faixa.start as i32 * 12);
            gl.bind_vertex_array(None);
        }
    }

    /// Linhas da faixa, com meia `largura` em pixels; com `atras`, mostra também as que estão escondidas, mais fracas.
    pub fn linhas(&self, gl: &glow::Context, m: &MalhaGpu, faixa: &Range<u32>, desloca: Vec3, cor: [f32; 4], largura: f32, atras: bool) {
        unsafe {
            let p = &self.linha;
            gl.use_program(Some(p.id));
            gl.uniform_3_f32_slice(p.em("desloca"), &desloca.to_array());
            gl.bind_vertex_array(Some(m.lin.0));
            // Um halo claro por baixo, para a linha aparecer também nos vales escuros.
            let traco = |cor: [f32; 4], larga: f32, a: f32| {
                gl.uniform_1_f32(p.em("largura"), larga);
                gl.uniform_4_f32(p.em("cor"), cor[0], cor[1], cor[2], cor[3] * a);
                gl.draw_elements(glow::LINES, faixa.len() as i32 * 2, glow::UNSIGNED_INT, faixa.start as i32 * 8);
            };
            gl.enable(glow::BLEND);
            gl.blend_func(glow::ONE, glow::ONE_MINUS_SRC_ALPHA);
            gl.depth_mask(false);
            if atras {
                gl.depth_func(glow::GREATER);
                traco(cor, largura, 0.16);
            }
            gl.depth_func(glow::LEQUAL);
            traco([1.0; 4], largura * 2.1, 0.85);
            traco(cor, largura, 1.0);
            gl.depth_mask(true);
            gl.depth_func(glow::LESS);
            gl.disable(glow::BLEND);
            gl.bind_vertex_array(None);
        }
    }

    /// Folha translúcida: o plano de corte.
    pub fn folha(&self, gl: &glow::Context, q: &[Vec3; 4], cor: [f32; 4]) {
        unsafe {
            let p = &self.liso;
            gl.use_program(Some(p.id));
            gl.uniform_3_f32_slice(p.em("desloca"), &[0.0; 3]);
            gl.uniform_4_f32_slice(p.em("cor"), &cor);
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.folha.1));
            gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, bytes(q), glow::DYNAMIC_DRAW);
            gl.bind_vertex_array(Some(self.folha.0));
            gl.enable(glow::BLEND);
            gl.blend_func(glow::ONE, glow::ONE_MINUS_SRC_ALPHA);
            gl.depth_mask(false);
            gl.draw_arrays(glow::TRIANGLE_FAN, 0, 4);
            gl.depth_mask(true);
            gl.disable(glow::BLEND);
            gl.bind_vertex_array(None);
            gl.bind_buffer(glow::ARRAY_BUFFER, None);
        }
    }

    pub fn terminar(&self, gl: &glow::Context) {
        unsafe {
            gl.bind_texture(glow::TEXTURE_BUFFER, None);
            gl.disable(glow::DEPTH_TEST);
            gl.enable(glow::BLEND);
            gl.use_program(None);
        }
    }
}

impl MalhaGpu {
    pub fn nova(gl: &glow::Context, v: &[Vec3], tris: &[[u32; 3]], linhas: &[[u32; 2]], por_triangulo: bool) -> Result<Self, String> {
        unsafe {
            let vbo = gl.create_buffer()?;
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
            gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, bytes(v), glow::STATIC_DRAW);
            let indices = || -> Result<_, String> {
                let (vao, ebo) = (gl.create_vertex_array()?, gl.create_buffer()?);
                gl.bind_vertex_array(Some(vao));
                gl.enable_vertex_attrib_array(0);
                gl.vertex_attrib_pointer_f32(0, 3, glow::FLOAT, false, 12, 0);
                gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(ebo));
                gl.bind_vertex_array(None);
                Ok((vao, ebo))
            };
            let (tri, lin) = (indices()?, indices()?);
            gl.bind_buffer(glow::ARRAY_BUFFER, None);
            let cores = if por_triangulo { Some((gl.create_buffer()?, gl.create_texture()?)) } else { None };
            let m = MalhaGpu { vbo, tri, lin, cores };
            m.trocar(gl, tris, linhas);
            Ok(m)
        }
    }

    /// Nova ordem de triângulos e novas linhas, sobre os mesmos vértices.
    pub fn trocar(&self, gl: &glow::Context, tris: &[[u32; 3]], linhas: &[[u32; 2]]) {
        unsafe {
            for (b, dados) in [(self.tri.1, bytes(tris)), (self.lin.1, bytes(linhas))] {
                gl.bind_buffer(glow::ARRAY_BUFFER, Some(b));
                gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, dados, glow::DYNAMIC_DRAW);
            }
            gl.bind_buffer(glow::ARRAY_BUFFER, None);
        }
    }

    pub fn pintar(&self, gl: &glow::Context, cores: &[[u8; 4]]) {
        let Some((b, t)) = self.cores else { return };
        unsafe {
            gl.bind_buffer(glow::TEXTURE_BUFFER, Some(b));
            gl.buffer_data_u8_slice(glow::TEXTURE_BUFFER, bytes(cores), glow::DYNAMIC_DRAW);
            gl.bind_texture(glow::TEXTURE_BUFFER, Some(t));
            gl.tex_buffer(glow::TEXTURE_BUFFER, glow::RGBA8, Some(b));
            gl.bind_texture(glow::TEXTURE_BUFFER, None);
            gl.bind_buffer(glow::TEXTURE_BUFFER, None);
        }
    }

    pub fn apagar(self, gl: &glow::Context) {
        unsafe {
            gl.delete_buffer(self.vbo);
            for (v, b) in [self.tri, self.lin] {
                gl.delete_vertex_array(v);
                gl.delete_buffer(b);
            }
            if let Some((b, t)) = self.cores {
                gl.delete_texture(t);
                gl.delete_buffer(b);
            }
        }
    }
}
