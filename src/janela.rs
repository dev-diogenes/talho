//! A janela: estado do programa, trabalhos em segundo plano e edição.
//! O painel fica em `janela/painel.rs` e a vista 3D em `janela/tela.rs`.

mod painel;
mod roteiro;
mod tela;

use crate::gpu::Pintor;
use eframe::egui::{self, Color32, Key, Modifiers};
use glam::{Mat4, Vec2, Vec3, Vec4};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::sync::{Arc, Mutex};
use talho::arquivos::{self, Corpo, CoresCorpo};
use talho::bordas::{self, Modo};
use talho::bvh::Bvh;
use talho::corte::{self, Peca};
use talho::grupos::{agrupar, linhas_da_peca, Grupos};
use talho::malha::{cor_automatica, Cor, Malha, Modelo, NADA};
use talho::suavizar::suavizar;
use talho::{pinos, pintura, plano};

const DESTAQUE: Color32 = Color32::from_rgb(176, 78, 44);
const AVISO: Color32 = Color32::from_rgb(150, 84, 0);
const ALTURA_PADRAO: f32 = 150.0;

/// Uma peça pronta, com o que a tela precisa para mostrar e clicar nela.
struct Dados {
    id: u64,
    p: Peca,
    bvh: Bvh,
    linhas: Vec<[u32; 2]>,
    /// Triângulos com a pele primeiro e as faces de corte depois.
    tris: Vec<[u32; 3]>,
    pele: u32,
    centro: Vec3,
    raio: f32,
}

impl Dados {
    fn novo(p: Peca) -> Arc<Self> {
        static CONTA: AtomicU64 = AtomicU64::new(1);
        let (a, b) = p.malha.limites();
        let (bvh, linhas) = rayon::join(|| Bvh::nova(&p.malha), || linhas_da_peca(&p));
        let lado = |pele: bool| p.malha.t.iter().zip(&p.classe).filter(move |x| (*x.1 == corte::PELE) == pele).map(|x| *x.0);
        let mut tris: Vec<[u32; 3]> = lado(true).collect();
        let pele = tris.len() as u32;
        tris.extend(lado(false));
        Arc::new(Dados {
            id: CONTA.fetch_add(1, Ordering::Relaxed),
            bvh,
            linhas,
            tris,
            pele,
            centro: (a + b) * 0.5,
            raio: (b - a).length() * 0.5,
            p,
        })
    }

    fn ruim(&self) -> bool {
        self.p.abertas > 0 || self.p.volume <= 0.0
    }
}

#[derive(Clone)]
struct PecaTela {
    d: Arc<Dados>,
    nome: String,
    visivel: bool,
}

/// Põe as peças em ordem de tamanho e dá nome a elas.
fn arrumar(d: Vec<(Arc<Dados>, bool)>, paleta: &[Cor]) -> Vec<PecaTela> {
    let x: Vec<_> = d.iter().map(|(d, _)| (d.p.pino, d.p.cor, d.p.volume)).collect();
    corte::ordem_e_nomes(&x, paleta).into_iter().map(|(i, nome)| PecaTela { d: d[i].0.clone(), nome, visivel: d[i].1 }).collect()
}

/// Tudo o que o desfazer precisa guardar. As partes grandes são compartilhadas.
#[derive(Clone)]
struct Estado {
    malha: Arc<Malha>,
    viz: Arc<Vec<u32>>,
    bvh: Arc<Bvh>,
    rotulo: Arc<Vec<u16>>,
    paleta: Vec<Cor>,
    ativa: usize,
    pecas: Vec<PecaTela>,
}

impl Estado {
    fn novo(m: Modelo) -> Self {
        let (viz, bvh) = rayon::join(|| m.malha.vizinhanca(), || Bvh::nova(&m.malha));
        let ativa = if m.paleta.len() > 1 { 1 } else { 0 };
        Estado {
            malha: Arc::new(m.malha),
            viz: Arc::new(viz),
            bvh: Arc::new(bvh),
            rotulo: Arc::new(m.rotulo),
            paleta: m.paleta,
            ativa,
            pecas: vec![],
        }
    }

    fn modelo(&self) -> Modelo {
        Modelo { malha: (*self.malha).clone(), rotulo: (*self.rotulo).clone(), paleta: self.paleta.clone() }
    }

    /// Tira da paleta as cores que nenhum triângulo usa.
    fn tirar_sem_uso(&mut self) {
        let mut usada = vec![false; self.paleta.len()];
        self.rotulo.iter().for_each(|&r| usada[r as usize] = true);
        if usada.iter().all(|&u| u) {
            return;
        }
        let mut novo = vec![0u16; usada.len()];
        let mut k = 0;
        for (i, &u) in usada.iter().enumerate() {
            novo[i] = k;
            k += u as u16;
        }
        let mut it = usada.iter();
        self.paleta.retain(|_| *it.next().unwrap());
        Arc::make_mut(&mut self.rotulo).iter_mut().for_each(|r| *r = novo[*r as usize]);
        self.ativa = (novo[self.ativa] as usize).min(self.paleta.len() - 1);
    }
}

/// O que a vista do modelo mostra: a pintura atual ou uma prévia.
#[derive(Clone)]
struct Vista {
    malha: Arc<Malha>,
    rotulo: Arc<Vec<u16>>,
    grupos: Arc<Grupos>,
    paleta: Vec<Cor>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Ajuste {
    /// Subdivisão de uma cor.
    Dividir { cor: usize, modo: Modo, detalhe: f32, escala: f32, angulo: f32, area_min: f32 },
    Suavizar(usize),
}

/// Vales de uma malha numa largura, para não refazer enquanto só o detalhe muda.
type ValesProntos = Arc<Mutex<Option<(Arc<Malha>, f32, Arc<Vec<f32>>)>>>;

/// Prévia ao vivo: recalcula em segundo plano a cada mudança nos controles.
#[derive(Default)]
struct Previa {
    correndo: Option<Receiver<Feita>>,
    pronta: Option<Feita>,
    vales: ValesProntos,
}

struct Feita {
    versao: u64,
    ajuste: Ajuste,
    vista: Vista,
    partes: usize,
}

enum Pronto {
    Aberto { estado: Estado, caminho: PathBuf, escalado: bool },
    Mudou(Estado, String),
    Pecas { pecas: Vec<PecaTela>, texto: String, aviso: bool, afastar: bool },
    Vales(Vec<f32>),
    Salvo(String),
    Nada,
    Erro(String),
}

struct Trabalho {
    nome: &'static str,
    rx: Receiver<Pronto>,
    progresso: Arc<AtomicU32>,
}

#[derive(Clone, Copy, PartialEq)]
enum Ferramenta {
    Girar,
    Balde,
    Pincel,
    /// Risca uma linha na tela para definir o plano de corte.
    Faca,
    /// Clica numa face de corte para pôr um pino.
    Pino,
}

/// O que fica sozinho na tela.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Foco {
    Grupo(usize),
    Cor(u16),
    Peca(usize),
}

/// Plano de corte em edição: inclinação e giro em graus, passando por um ponto.
#[derive(Clone, Copy)]
struct PlanoTela {
    inclina: f32,
    giro: f32,
    ponto: Vec3,
}

impl PlanoTela {
    fn normal(&self) -> Vec3 {
        let (si, ci) = self.inclina.to_radians().sin_cos();
        let (sg, cg) = self.giro.to_radians().sin_cos();
        Vec3::new(si * cg, si * sg, ci).normalize()
    }
    /// Plano pela normal, sempre com ela para cima.
    fn de(n: Vec3, ponto: Vec3) -> Self {
        let n = if n.z < 0.0 { -n } else { n };
        PlanoTela { inclina: n.z.clamp(-1.0, 1.0).acos().to_degrees(), giro: n.y.atan2(n.x).to_degrees(), ponto }
    }
}

#[derive(Clone, Copy)]
struct Camera {
    alvo: Vec3,
    dist: f32,
    giro: f32,
    inclina: f32,
}

impl Camera {
    fn eixos(&self) -> (Vec3, Vec3, Vec3) {
        let (s, c) = self.giro.sin_cos();
        let (si, ci) = self.inclina.sin_cos();
        let tras = Vec3::new(s * ci, -c * ci, si);
        let dir = Vec3::new(c, s, 0.0);
        (dir, tras.cross(dir), tras)
    }
    fn olho(&self) -> Vec3 {
        self.alvo + self.eixos().2 * self.dist
    }
    const ABERTURA: f32 = 0.6;

    fn matriz(&self, aspecto: f32) -> Mat4 {
        let (dir, cima, tras) = self.eixos();
        let perto = self.dist * 0.02;
        let longe = self.dist * 20.0;
        let f = 1.0 / (Self::ABERTURA * 0.5).tan();
        let o = self.olho();
        // Projeção e câmera no padrão do OpenGL (profundidade de -1 a 1).
        let projeta = Mat4::from_cols(
            Vec4::new(f / aspecto, 0.0, 0.0, 0.0),
            Vec4::new(0.0, f, 0.0, 0.0),
            Vec4::new(0.0, 0.0, (longe + perto) / (perto - longe), -1.0),
            Vec4::new(0.0, 0.0, 2.0 * longe * perto / (perto - longe), 0.0),
        );
        let ve = Mat4::from_cols(
            Vec4::new(dir.x, cima.x, tras.x, 0.0),
            Vec4::new(dir.y, cima.y, tras.y, 0.0),
            Vec4::new(dir.z, cima.z, tras.z, 0.0),
            Vec4::new(-dir.dot(o), -cima.dot(o), -tras.dot(o), 1.0),
        );
        projeta * ve
    }
    /// Raio que sai do olho e passa pelo ponto da tela (`p` de -1 a 1, y para cima).
    fn raio(&self, p: Vec2, aspecto: f32) -> (Vec3, Vec3) {
        let (d, c, t) = self.eixos();
        let k = (Self::ABERTURA * 0.5).tan();
        (self.olho(), (d * p.x * k * aspecto + c * p.y * k - t).normalize())
    }
    fn enquadrar(m: &Malha) -> Self {
        let (a, b) = m.limites();
        Camera { alvo: (a + b) * 0.5, dist: ((b - a).length() * 0.5 / (Self::ABERTURA * 0.5).tan()).max(1.0), giro: 0.0, inclina: 0.12 }
    }
}

pub struct Talho {
    estado: Option<Estado>,
    antes: Vec<Estado>,
    depois: Vec<Estado>,
    /// Muda a cada alteração da pintura ou da malha.
    versao: u64,
    caminho: PathBuf,
    nome: String,
    altura: f32,

    camera: Camera,
    ferramenta: Ferramenta,
    raio_pincel: f32,
    parar_bordas: bool,
    /// Leva a tinta às dobras e ao verso de paredes de até `parede` mm.
    por_dentro: bool,
    parede: f32,
    vales: Option<Arc<Vec<f32>>>,
    /// Último triângulo pintado no traço em andamento.
    pintando: Option<u32>,

    bordas: bordas::Opcoes,
    so_ativa: bool,
    suave: usize,
    ver_suave: bool,
    previa: Previa,
    corte: corte::Opcoes,
    juntar_cor: bool,

    ver_pecas: bool,
    /// Vista explodida: no modelo pintado e nas peças.
    explodido: [bool; 2],
    afastar: f32,
    escolhida: Option<u64>,
    plano: Option<PlanoTela>,
    risco: Option<[egui::Pos2; 2]>,
    pinos: pinos::Opcoes,
    pino_auto: bool,

    vista: Option<Vista>,
    foco: Option<Foco>,
    foco_lista: Option<Foco>,

    trabalho: Option<Trabalho>,
    mensagem: (String, bool),
    cor_nova: bool,
    gl: Arc<Mutex<tela::Grafico>>,
    roteiro: roteiro::Roteiro,
}

impl Talho {
    pub fn novo(cc: &eframe::CreationContext) -> Result<Self, String> {
        painel::estilo(&cc.egui_ctx);
        let gl = cc.gl.as_ref().ok_or("Esta placa de vídeo não tem OpenGL.")?;
        let g = tela::Grafico::novo(Pintor::novo(gl)?);
        let mut t = Talho {
            estado: None,
            antes: vec![],
            depois: vec![],
            versao: 1,
            caminho: PathBuf::new(),
            nome: String::new(),
            altura: 0.0,
            camera: Camera { alvo: Vec3::ZERO, dist: 100.0, giro: 0.0, inclina: 0.12 },
            ferramenta: Ferramenta::Balde,
            raio_pincel: 3.0,
            parar_bordas: false,
            por_dentro: true,
            parede: 2.5,
            vales: None,
            pintando: None,
            bordas: bordas::Opcoes { modo: Modo::Vales, detalhe: 0.5, escala: 1.5, angulo: 35.0, area_min: 40.0 },
            so_ativa: false,
            suave: 6,
            ver_suave: false,
            previa: Previa::default(),
            corte: corte::Opcoes::default(),
            juntar_cor: false,
            ver_pecas: false,
            explodido: [false; 2],
            afastar: 0.4,
            escolhida: None,
            plano: None,
            risco: None,
            pinos: pinos::Opcoes { diametro: 3.0, ..Default::default() },
            pino_auto: true,
            vista: None,
            foco: None,
            foco_lista: None,
            trabalho: None,
            mensagem: (String::new(), false),
            cor_nova: false,
            gl: Arc::new(Mutex::new(g)),
            roteiro: roteiro::Roteiro::do_ambiente(),
        };
        if let Some(p) = std::env::args_os().nth(1) {
            t.abrir(PathBuf::from(p), &cc.egui_ctx);
        }
        Ok(t)
    }

    // ------------------------------------------------------------ trabalhos

    fn iniciar(&mut self, ctx: &egui::Context, nome: &'static str, f: impl FnOnce(&AtomicU32) -> Pronto + Send + 'static) {
        if self.trabalho.is_some() {
            return;
        }
        let (tx, rx) = channel();
        let progresso = Arc::new(AtomicU32::new(0));
        let (p, ctx) = (progresso.clone(), ctx.clone());
        em_paralelo(move || {
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(&p)))
                .unwrap_or_else(|_| Pronto::Erro(format!("Algo deu errado em “{nome}”. O modelo não foi alterado.")));
            let _ = tx.send(r);
            ctx.request_repaint();
        });
        self.trabalho = Some(Trabalho { nome, rx, progresso });
    }

    fn abrir(&mut self, p: PathBuf, ctx: &egui::Context) {
        self.iniciar(ctx, "Abrindo", move |_| match arquivos::abrir(&p) {
            Err(e) => Pronto::Erro(e),
            Ok(mut m) => {
                let (a, b) = m.malha.limites();
                let maior = (b - a).max_element();
                if maior <= 0.0 {
                    return Pronto::Erro("O modelo não tem volume.".into());
                }
                // Geradores por IA gravam com 1 ou 2 unidades de altura; não são milímetros.
                let escalado = maior < 5.0;
                if escalado {
                    let k = ALTURA_PADRAO / maior;
                    m.malha.v.iter_mut().for_each(|v| *v *= k);
                }
                if m.malha.volume() < 0.0 {
                    m.malha.t.iter_mut().for_each(|t| t.swap(1, 2));
                }
                Pronto::Aberto { estado: Estado::novo(m), caminho: p, escalado }
            }
        });
    }

    fn receber(&mut self) {
        let Some(r) = self.trabalho.as_ref().and_then(|t| t.rx.try_recv().ok()) else { return };
        self.trabalho = None;
        match r {
            Pronto::Aberto { estado, caminho, escalado } => {
                let abertas = estado.viz.iter().filter(|&&h| h == NADA).count();
                let (a, b) = estado.malha.limites();
                let t = b - a;
                self.nome = caminho.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                self.caminho = caminho;
                self.camera = Camera::enquadrar(&estado.malha);
                // Medidas iniciais proporcionais à peça.
                let k = t.max_element() / 100.0;
                self.bordas.escala = arred(k);
                self.bordas.area_min = arred(k * k * 40.0);
                self.raio_pincel = arred(k * 2.0);
                self.parede = arred(k * 1.7);
                let mut s = format!("{} triângulos, {} cor(es).", milhar(estado.malha.t.len()), estado.paleta.len());
                if escalado {
                    s += &format!(" O arquivo não tinha tamanho real: ajustei para {ALTURA_PADRAO:.0} mm. Confira a altura.");
                }
                if abertas > 0 {
                    s += &format!(" {abertas} arestas abertas no original; são fechadas ao dividir.");
                }
                self.mensagem = (s, escalado);
                self.estado = Some(estado);
                self.antes.clear();
                self.depois.clear();
                (self.so_ativa, self.ver_suave, self.explodido) = (false, false, [false; 2]);
                self.mudou();
            }
            Pronto::Mudou(e, s) => {
                self.guardar();
                self.estado = Some(e);
                self.mensagem = (s, false);
                self.mudou();
            }
            Pronto::Pecas { pecas, texto, aviso, afastar } => {
                self.guardar();
                self.mensagem = (texto, aviso);
                if let Some(e) = &mut self.estado {
                    e.pecas = pecas;
                }
                let estava = self.ver_pecas;
                self.ver_pecas = true;
                (self.escolhida, self.plano, self.foco) = (None, None, None);
                if self.ferramenta == Ferramenta::Faca {
                    self.ferramenta = Ferramenta::Girar;
                }
                if afastar {
                    self.explodido[1] = true;
                }
                if !estava || afastar {
                    self.enquadrar();
                }
            }
            Pronto::Vales(v) => self.vales = Some(Arc::new(v)),
            Pronto::Salvo(s) => self.mensagem = (s, false),
            Pronto::Nada => {}
            Pronto::Erro(s) => self.mensagem = (s, true),
        }
    }

    // ------------------------------------------------------------ prévia

    /// O que a prévia deveria estar mostrando agora.
    fn ajuste(&self) -> Option<Ajuste> {
        let e = self.estado.as_ref()?;
        if self.ver_pecas || self.trabalho.is_some() || self.pintando.is_some() {
            return None;
        }
        let b = &self.bordas;
        if self.so_ativa {
            return Some(Ajuste::Dividir { cor: e.ativa, modo: b.modo, detalhe: b.detalhe, escala: b.escala, angulo: b.angulo, area_min: b.area_min });
        }
        self.ver_suave.then_some(Ajuste::Suavizar(self.suave))
    }

    /// Recebe a prévia pronta e, se os controles mudaram, pede outra.
    fn atualizar_previa(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.previa.correndo {
            match rx.try_recv() {
                Ok(f) => {
                    self.previa.correndo = None;
                    if f.versao == self.versao {
                        self.previa.pronta = Some(f);
                    }
                }
                Err(TryRecvError::Disconnected) => {
                    // O cálculo falhou: sai da prévia em vez de tentar sem parar.
                    self.previa.correndo = None;
                    (self.so_ativa, self.ver_suave) = (false, false);
                    self.mensagem = ("Não consegui calcular a prévia com estes valores.".into(), true);
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        let Some(quero) = self.ajuste() else {
            if self.trabalho.is_none() {
                self.previa.pronta = None;
            }
            return;
        };
        if let Some(f) = &self.previa.pronta {
            if f.versao == self.versao && f.ajuste == quero {
                return;
            }
            // Outra cor ou outro tipo de prévia: a antiga não serve nem de transição.
            let mesma = match (f.ajuste, quero) {
                (Ajuste::Dividir { cor: a, .. }, Ajuste::Dividir { cor: b, .. }) => a == b,
                (Ajuste::Suavizar(_), Ajuste::Suavizar(_)) => true,
                _ => false,
            };
            if !mesma || f.versao != self.versao {
                self.previa.pronta = None;
            }
        }
        if self.previa.correndo.is_some() {
            return;
        }
        let (tx, rx) = channel();
        let (e, ctx, versao, vales) = (self.estado.clone().unwrap(), ctx.clone(), self.versao, self.previa.vales.clone());
        em_paralelo(move || {
            if let Ok(f) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| calcular_previa(&e, quero, versao, &vales))) {
                let _ = tx.send(f);
            }
            drop(tx);
            ctx.request_repaint();
        });
        self.previa.correndo = Some(rx);
    }

    /// Prévia que está na tela, se houver.
    fn na_previa(&self) -> Option<&Feita> {
        self.previa.pronta.as_ref().filter(|_| !self.ver_pecas && (self.so_ativa || self.ver_suave))
    }

    /// Torna definitiva a divisão mostrada.
    fn aplicar_divisao(&mut self) {
        let Some(f) = self.previa.pronta.take() else { return };
        self.guardar();
        let e = self.estado.as_mut().unwrap();
        e.rotulo = f.vista.rotulo;
        e.paleta = f.vista.paleta;
        self.so_ativa = false;
        self.mensagem = (format!("Região dividida em {} partes.", f.partes), false);
        self.mudou();
    }

    // ------------------------------------------------------------ edição

    fn guardar(&mut self) {
        if let Some(e) = &self.estado {
            self.antes.push(e.clone());
            if self.antes.len() > 30 {
                self.antes.remove(0);
            }
            // Peças ocupam memória; só os passos recentes as guardam.
            let n = self.antes.len();
            if n > 8 {
                self.antes[n - 9].pecas.clear();
            }
            self.depois.clear();
        }
    }

    /// A pintura ou a malha mudou: as peças já calculadas não valem mais.
    fn mudou(&mut self) {
        self.versao += 1;
        self.cor_nova = true;
        self.ver_pecas = false;
        (self.escolhida, self.plano, self.foco) = (None, None, None);
        if matches!(self.ferramenta, Ferramenta::Faca | Ferramenta::Pino) {
            self.ferramenta = Ferramenta::Balde;
        }
        let Some(e) = &mut self.estado else { return };
        e.pecas.clear();
        if self.vista.as_ref().is_none_or(|v| !Arc::ptr_eq(&v.malha, &e.malha)) {
            self.vales = None;
            let (a, b) = e.malha.limites();
            self.altura = b.z - a.z;
        }
    }

    /// Refaz as regiões da tela quando a pintura muda; no meio de um traço, espera.
    fn atualizar_vista(&mut self) {
        let Some(e) = &self.estado else { return };
        if !self.cor_nova || self.pintando.is_some() {
            return;
        }
        // Trocar só o tom de uma cor não mexe nas regiões.
        let grupos = match &self.vista {
            Some(v) if Arc::ptr_eq(&v.malha, &e.malha) && Arc::ptr_eq(&v.rotulo, &e.rotulo) && v.paleta.len() == e.paleta.len() => v.grupos.clone(),
            _ => Arc::new(agrupar(&e.malha, &e.rotulo, &e.viz, e.paleta.len())),
        };
        self.vista = Some(Vista { malha: e.malha.clone(), rotulo: e.rotulo.clone(), grupos, paleta: e.paleta.clone() });
        self.cor_nova = false;
    }

    /// Quanto as partes estão afastadas na vista atual.
    fn afastamento(&self) -> f32 {
        // Com o plano à mostra as peças voltam ao lugar, para o corte cair onde se vê.
        if self.explodido[self.ver_pecas as usize] && self.plano.is_none() && self.ferramenta != Ferramenta::Faca {
            self.afastar
        } else {
            0.0
        }
    }

    /// Mostra tudo, inclusive as peças afastadas, sem mudar o ângulo.
    fn enquadrar(&mut self) {
        let Some(e) = &self.estado else { return };
        let mut c = Camera::enquadrar(&e.malha);
        c.dist *= 1.0 + self.afastamento() * 0.75;
        self.camera = Camera { giro: self.camera.giro, inclina: self.camera.inclina, ..c };
    }

    fn alternar_explodir(&mut self) {
        let v = &mut self.explodido[self.ver_pecas as usize];
        *v = !*v;
        self.enquadrar();
    }

    fn desfazer(&mut self, refazer: bool) {
        if self.trabalho.is_some() || self.pintando.is_some() {
            return;
        }
        let (de, para) = if refazer { (&mut self.depois, &mut self.antes) } else { (&mut self.antes, &mut self.depois) };
        let Some(novo) = de.pop() else { return };
        para.push(self.estado.replace(novo).unwrap());
        let (pecas, ver) = (self.estado.as_ref().unwrap().pecas.clone(), self.ver_pecas);
        self.mudou();
        self.ver_pecas = ver && !pecas.is_empty();
        self.estado.as_mut().unwrap().pecas = pecas;
    }

    fn balde(&mut self, tri: u32) {
        let e = self.estado.as_ref().unwrap();
        let (de, para) = (e.rotulo[tri as usize], e.ativa as u16);
        if de == para {
            return;
        }
        self.guardar();
        let e = self.estado.as_mut().unwrap();
        let (viz, malha, bvh) = (e.viz.clone(), e.malha.clone(), e.bvh.clone());
        let rot = Arc::make_mut(&mut e.rotulo);
        rot[tri as usize] = para;
        let mut pilha = vec![tri];
        while let Some(t) = pilha.pop() {
            for &h in &viz[t as usize * 3..t as usize * 3 + 3] {
                if h != NADA && rot[h as usize / 3] == de {
                    rot[h as usize / 3] = para;
                    pilha.push(h / 3);
                }
            }
        }
        if self.por_dentro {
            pintura::completar(&malha, &viz, &bvh, rot, tri, Some(de), self.parede);
        }
        self.mudou();
    }

    fn pincelar(&mut self, tri: u32, p: Vec3) {
        let raio = self.raio_pincel;
        let vales = if self.parar_bordas { self.vales.clone() } else { None };
        let limite = 0.012 + 0.16 * (1.0 - self.bordas.detalhe).powi(2);
        let (por_dentro, parede) = (self.por_dentro, self.parede);
        let e = self.estado.as_mut().unwrap();
        let (malha, viz, bvh, para) = (e.malha.clone(), e.viz.clone(), e.bvh.clone(), e.ativa as u16);
        let rot = Arc::make_mut(&mut e.rotulo);
        let mut mudou = false;
        // Numa parede fina o pincel pinta também o verso, com o mesmo tamanho.
        let verso = if por_dentro { pintura::outro_lado(&malha, &bvh, tri, p, parede) } else { None };
        for (tri, p) in std::iter::once((tri, p)).chain(verso) {
            let mut visto = rustc_hash::FxHashSet::default();
            let mut pilha = vec![tri];
            visto.insert(tri);
            while let Some(t) = pilha.pop() {
                mudou |= rot[t as usize] != para;
                rot[t as usize] = para;
                if let Some(v) = &vales {
                    // No fundo do vale a tinta chega, mas não atravessa.
                    if malha.t[t as usize].iter().any(|&k| v[k as usize] > limite) {
                        continue;
                    }
                }
                for &h in &viz[t as usize * 3..t as usize * 3 + 3] {
                    let o = h / 3;
                    if h == NADA || visto.contains(&o) {
                        continue;
                    }
                    let perto = malha.tri(o as usize).iter().any(|q| q.distance(p) < raio);
                    if perto || malha.centro_tri(o as usize).distance(p) < raio {
                        visto.insert(o);
                        pilha.push(o);
                    }
                }
            }
        }
        if mudou {
            self.mudou();
        }
    }

    /// Fim do traço: a tinta chega às dobras que ficaram dentro da região.
    fn soltar_pincel(&mut self) {
        let Some(t) = self.pintando.take() else { return };
        if self.por_dentro {
            let e = self.estado.as_mut().unwrap();
            let (malha, viz, bvh) = (e.malha.clone(), e.viz.clone(), e.bvh.clone());
            if pintura::completar(&malha, &viz, &bvh, &mut Arc::make_mut(&mut e.rotulo)[..], t, None, self.parede) > 0 {
                self.mudou();
            }
        }
    }

    fn detectar(&mut self, ctx: &egui::Context) {
        let Some(mut e) = self.estado.clone() else { return };
        let op = self.bordas;
        self.iniciar(ctx, "Procurando bordas", move |_| {
            let (parte, n) = bordas::detectar(&e.malha, &e.viz, &op);
            if n > 4000 {
                return Pronto::Erro(format!("Saíram {n} partes. Diminua o detalhe ou aumente a parte mínima."));
            }
            let mut rot: Vec<u16> = parte.iter().map(|&p| p as u16).collect();
            pintura::prender_soltas(&e.malha, &e.viz, &e.bvh, &mut rot, op.area_min);
            // A maior parte é a Parte 1, e assim por diante.
            let (novo, usadas) = por_tamanho(&e.malha, &rot, n);
            rot.iter_mut().for_each(|r| *r = novo[*r as usize]);
            e.rotulo = Arc::new(rot);
            e.paleta = (0..usadas).map(|i| Cor { nome: format!("Parte {}", i + 1), rgb: cor_automatica(i) }).collect();
            e.ativa = e.ativa.min(usadas - 1);
            Pronto::Mudou(e, format!("{usadas} partes encontradas. Com o balde, junte as que devem sair na mesma peça."))
        });
    }

    fn juntar_pequenas(&mut self, ctx: &egui::Context) {
        let Some(mut e) = self.estado.clone() else { return };
        let area = self.bordas.area_min;
        self.iniciar(ctx, "Juntando as pequenas", move |_| {
            let n = pintura::juntar_pequenas(&e.malha, &e.viz, &e.bvh, &mut Arc::make_mut(&mut e.rotulo)[..], area);
            if n == 0 {
                return Pronto::Salvo(format!("Nenhuma parte menor que {area:.0} mm²."));
            }
            e.tirar_sem_uso();
            Pronto::Mudou(e, format!("{n} partezinhas menores que {area:.0} mm² foram juntadas às vizinhas."))
        });
    }

    fn alisar(&mut self, ctx: &egui::Context) {
        let Some(e) = self.estado.clone() else { return };
        let voltas = self.suave;
        self.ver_suave = false;
        self.iniciar(ctx, "Suavizando a fronteira", move |_| {
            let m = suavizar(&e.modelo(), &e.viz, voltas);
            let ativa = e.ativa;
            let mut e = Estado::novo(m);
            e.ativa = ativa;
            Pronto::Mudou(e, "Fronteira suavizada.".into())
        });
    }

    fn redimensionar(&mut self, ctx: &egui::Context) {
        let Some(e) = self.estado.clone() else { return };
        let (a, b) = e.malha.limites();
        let k = self.altura / (b.z - a.z);
        if !(k.is_finite() && k > 0.0) || (k - 1.0).abs() < 1e-5 {
            return;
        }
        self.camera.alvo *= k;
        self.camera.dist *= k;
        self.bordas.escala = arred(self.bordas.escala * k);
        self.bordas.area_min = arred(self.bordas.area_min * k * k);
        self.raio_pincel = arred(self.raio_pincel * k);
        self.parede = arred(self.parede * k);
        self.iniciar(ctx, "Mudando o tamanho", move |_| {
            let mut m = e.modelo();
            m.malha.v.iter_mut().for_each(|v| *v *= k);
            let ativa = e.ativa;
            let mut e = Estado::novo(m);
            e.ativa = ativa;
            Pronto::Mudou(e, "Tamanho alterado.".into())
        });
    }

    // ------------------------------------------------------------ peças

    fn dividir(&mut self, ctx: &egui::Context) {
        let Some(e) = self.estado.clone() else { return };
        let op = self.corte;
        self.iniciar(ctx, "Dividindo", move |p| {
            let (pecas, lixo) = corte::dividir(&e.modelo(), &e.bvh, &op, &|f| p.store((f * 1000.0) as u32, Ordering::Relaxed));
            let d: Vec<_> = pecas.into_iter().map(|p| (Dados::novo(p), true)).collect();
            let ruins = d.iter().filter(|d| d.0.ruim()).count();
            let mut texto = format!("{} peças.", d.len());
            if lixo > 0 {
                texto += &format!(" {lixo} fragmentos soltos ficaram de fora.");
            }
            if ruins > 0 {
                texto += &format!(" {ruins} com aviso: tente o outro tipo de corte ou ajuste a região.");
            }
            Pronto::Pecas { pecas: arrumar(d, &e.paleta), texto, aviso: ruins > 0, afastar: true }
        });
    }

    /// Peças em que o plano age: a escolhida ou todas as marcadas.
    fn alvos(&self) -> Vec<bool> {
        let Some(e) = &self.estado else { return vec![] };
        let so = self.escolhida.filter(|&id| e.pecas.iter().any(|p| p.d.id == id && p.visivel));
        e.pecas.iter().map(|p| p.visivel && so.is_none_or(|id| p.d.id == id)).collect()
    }

    /// Mostra o plano no meio do que vai ser cortado.
    fn por_plano(&mut self, inclina: f32, giro: f32) {
        let Some(e) = &self.estado else { return };
        let alvos = self.alvos();
        let mut c: Vec<Vec3> = e.pecas.iter().zip(&alvos).filter(|x| *x.1).map(|x| x.0.d.centro).collect();
        if c.len() != 1 {
            let (a, b) = e.malha.limites();
            c = vec![(a + b) * 0.5];
        }
        self.ver_pecas = !e.pecas.is_empty();
        self.plano = Some(PlanoTela { inclina, giro, ponto: c[0] });
    }

    fn cortar_plano(&mut self, ctx: &egui::Context) {
        let (Some(e), Some(pl)) = (self.estado.clone(), self.plano) else { return };
        let alvos = self.alvos();
        let n = pl.normal();
        let pl = plano::Plano { n, d: n.dot(pl.ponto) };
        self.iniciar(ctx, "Cortando", move |_| {
            // Sem peças ainda: corta o modelo inteiro, de uma cor só.
            let (pecas, alvos): (Vec<(Arc<Dados>, bool)>, Vec<bool>) = if e.pecas.is_empty() {
                let area = e.modelo().areas();
                let cor = (0..area.len()).max_by(|&a, &b| area[a].total_cmp(&area[b])).unwrap_or(0) as u16;
                let m = Modelo { malha: (*e.malha).clone(), rotulo: vec![cor; e.malha.t.len()], paleta: e.paleta.clone() };
                let p = corte::dividir(&m, &e.bvh, &corte::Opcoes::default(), &|_| {}).0;
                p.into_iter().map(|p| ((Dados::novo(p), true), true)).unzip()
            } else {
                (e.pecas.iter().map(|p| (p.d.clone(), p.visivel)).collect(), alvos)
            };
            let mut numero = corte::proximo_corte(pecas.iter().map(|p| &p.0.p));
            let mut saida = vec![];
            let mut cortadas = 0;
            for ((d, visivel), alvo) in pecas.into_iter().zip(alvos) {
                match if alvo { plano::cortar(&d.p, &pl, numero) } else { None } {
                    Some(partes) => {
                        cortadas += 1;
                        numero += 1;
                        saida.extend(partes.into_iter().map(|p| (Dados::novo(p), true)));
                    }
                    None => saida.push((d, visivel)),
                }
            }
            if cortadas == 0 {
                return Pronto::Erro("O plano não passa por nenhuma das peças escolhidas.".into());
            }
            let ruins = saida.iter().filter(|d| d.0.ruim()).count();
            let mut texto = format!("{cortadas} peça(s) cortada(s). Agora são {}.", saida.len());
            if ruins > 0 {
                texto += &format!(" {ruins} com aviso: mude um pouco a posição do plano.");
            }
            Pronto::Pecas { pecas: arrumar(saida, &e.paleta), texto, aviso: ruins > 0, afastar: true }
        });
    }

    /// Pinos em todas as juntas das peças marcadas, ou um só no ponto clicado.
    fn criar_pinos(&mut self, ctx: &egui::Context, onde: Option<(usize, u32, Vec3)>) {
        let Some(e) = self.estado.clone() else { return };
        let op = pinos::Opcoes { diametro: if self.pino_auto { 0.0 } else { self.pinos.diametro }, ..self.pinos };
        self.iniciar(ctx, "Criando pinos", move |_| {
            let usar: Vec<bool> = e.pecas.iter().map(|p| p.visivel).collect();
            let mut pecas: Vec<Peca> = e.pecas.iter().map(|p| p.d.p.clone()).collect();
            let antes: Vec<usize> = pecas.iter().map(|p| p.malha.t.len()).collect();
            let texto = match onde {
                Some((i, tri, p)) => match pinos::em(&mut pecas, &usar, i, tri, p, &op) {
                    Ok(()) => "Pino criado.".to_string(),
                    Err(s) => return Pronto::Erro(s),
                },
                None => {
                    let r = pinos::automaticos(&mut pecas, &usar, &op);
                    if r.juntas == 0 {
                        return Pronto::Erro("Não há juntas sem pino entre as peças marcadas. Peças de encaixe não usam pino.".into());
                    }
                    let mut s = format!("{} pinos em {} juntas.", r.pinos, r.juntas - r.sem_espaco);
                    if r.sem_espaco > 0 {
                        s += &format!(" Em {} não coube: a junta é estreita ou a peça é fina.", r.sem_espaco);
                    }
                    if r.pinos == 0 {
                        return Pronto::Erro(s);
                    }
                    s
                }
            };
            let d = pecas
                .into_iter()
                .enumerate()
                .map(|(i, p)| match antes.get(i) {
                    Some(&n) if n == p.malha.t.len() => (e.pecas[i].d.clone(), usar[i]),
                    Some(_) => (Dados::novo(p), usar[i]),
                    None => (Dados::novo(p), true),
                })
                .collect();
            Pronto::Pecas { pecas: arrumar(d, &e.paleta), texto, aviso: false, afastar: false }
        });
    }

    // ------------------------------------------------------------ gravar

    fn salvar_projeto(&mut self, ctx: &egui::Context) {
        let Some(e) = self.estado.clone() else { return };
        let nome = format!("{} (pintado).3mf", self.nome);
        let Some(p) = self.dialogo().set_file_name(nome).add_filter("3MF", &["3mf"]).save_file() else { return };
        self.iniciar(ctx, "Salvando", move |_| {
            let c = [Corpo { nome: "Modelo", malha: &e.malha, cores: CoresCorpo::PorTriangulo(&e.rotulo) }];
            match arquivos::salvar_3mf(&c, &e.paleta, &p) {
                Ok(()) => Pronto::Salvo(format!("Salvo em {}", p.display())),
                Err(e) => Pronto::Erro(e),
            }
        });
    }

    fn dialogo(&self) -> rfd::FileDialog {
        let d = rfd::FileDialog::new();
        match self.caminho.parent() {
            Some(p) if p.is_dir() => d.set_directory(p),
            _ => d,
        }
    }

    fn exportar(&mut self, ctx: &egui::Context, stl: bool, destino: Option<PathBuf>) {
        let Some(e) = &self.estado else { return };
        let destino = destino.or_else(|| {
            if stl {
                self.dialogo().set_title("Pasta para os STL").pick_folder()
            } else {
                self.dialogo().set_file_name(format!("{} (peças).3mf", self.nome)).add_filter("3MF", &["3mf"]).save_file()
            }
        });
        let Some(destino) = destino else { return };
        let paleta = e.paleta.clone();
        let base = self.nome.clone();
        let mut lista: Vec<(String, u16, bool, Malha)> = vec![];
        for t in e.pecas.iter().filter(|p| p.visivel) {
            let p = &t.d.p;
            let junta = self.juntar_cor && !p.pino;
            match lista.iter_mut().find(|x| junta && !x.2 && x.1 == p.cor) {
                Some(x) => {
                    let b = x.3.v.len() as u32;
                    x.3.v.extend(&p.malha.v);
                    x.3.t.extend(p.malha.t.iter().map(|t| t.map(|k| k + b)));
                }
                None => {
                    let nome = if junta { paleta[p.cor as usize].nome.clone() } else { t.nome.clone() };
                    lista.push((nome, p.cor, p.pino, p.malha.clone()));
                }
            }
        }
        self.iniciar(ctx, "Exportando", move |_| {
            let r = if stl {
                let mut usados = std::collections::HashSet::new();
                lista.iter().try_for_each(|(n, _, _, m)| {
                    let raiz = limpar_nome(&format!("{base}__{n}"));
                    let mut nome = raiz.clone();
                    let mut k = 2;
                    while !usados.insert(nome.to_lowercase()) {
                        nome = format!("{raiz}_{k}");
                        k += 1;
                    }
                    arquivos::salvar_stl(m, &destino.join(format!("{nome}.stl")))
                })
            } else {
                let c: Vec<Corpo> =
                    lista.iter().map(|(n, c, _, m)| Corpo { nome: n, malha: m, cores: CoresCorpo::Uma(*c as usize) }).collect();
                arquivos::salvar_3mf(&c, &paleta, &destino)
            };
            match r {
                Ok(()) => Pronto::Salvo(format!("{} peça(s) em {}", lista.len(), destino.display())),
                Err(e) => Pronto::Erro(e),
            }
        });
    }

    fn escolher_arquivo(&mut self, ctx: &egui::Context) {
        if let Some(p) = self.dialogo().add_filter("Modelos 3D", &["stl", "obj", "3mf"]).pick_file() {
            self.abrir(p, ctx);
        }
    }

    fn teclado(&mut self, ctx: &egui::Context) {
        if ctx.egui_wants_keyboard_input() {
            return;
        }
        let k = |m: Modifiers, k: Key| ctx.input_mut(|i| i.consume_key(m, k));
        if k(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z) || k(Modifiers::COMMAND, Key::Y) {
            self.desfazer(true);
        }
        if k(Modifiers::COMMAND, Key::Z) {
            self.desfazer(false);
        }
        if k(Modifiers::COMMAND, Key::O) && self.trabalho.is_none() {
            self.escolher_arquivo(ctx);
        }
        if k(Modifiers::COMMAND, Key::S) && self.trabalho.is_none() {
            self.salvar_projeto(ctx);
        }
        if k(Modifiers::NONE, Key::E) && self.estado.is_some() {
            self.alternar_explodir();
        }
        if k(Modifiers::NONE, Key::Escape) {
            (self.plano, self.escolhida, self.so_ativa, self.ver_suave) = (None, None, false, false);
            if matches!(self.ferramenta, Ferramenta::Faca | Ferramenta::Pino) {
                self.ferramenta = Ferramenta::Girar;
            }
        }
        for (t, f) in [(Key::Num1, Ferramenta::Girar), (Key::Num2, Ferramenta::Balde), (Key::Num3, Ferramenta::Pincel)] {
            if k(Modifiers::NONE, t) {
                self.ferramenta = f;
            }
        }
    }
}

impl eframe::App for Talho {
    fn raw_input_hook(&mut self, _: &egui::Context, i: &mut egui::RawInput) {
        self.roteiro.entrada(i);
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.receber();
        self.teclado(&ctx);
        self.passo_roteiro(&ctx);
        let solto = ctx.input(|i| i.raw.dropped_files.first().map(|f| f.path().to_path_buf()));
        if let Some(p) = solto {
            self.abrir(p, &ctx);
        }
        self.atualizar_vista();
        self.atualizar_previa(&ctx);
        self.foco_lista = None;

        egui::Panel::top("barra").show(ui, |ui| {
            ui.add_space(4.0);
            self.barra(ui);
            ui.add_space(4.0);
        });
        egui::Panel::bottom("rodape").show(ui, |ui| {
            ui.add_space(3.0);
            self.rodape(ui);
            ui.add_space(3.0);
        });
        if self.estado.is_some() {
            egui::Panel::left("etapas").exact_size(336.0).resizable(false).show(ui, |ui| {
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    egui::Frame::new().inner_margin(egui::Margin { left: 4, right: 14, top: 0, bottom: 0 }).show(ui, |ui| self.painel(ui));
                });
            });
        }
        egui::CentralPanel::no_frame().show(ui, |ui| self.tela(ui, frame));
    }
}

fn em_paralelo(f: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new().stack_size(64 << 20).spawn(f).expect("criar linha de execução");
}

/// Número novo de cada rótulo, do maior para o menor em área, e quantos têm área.
fn por_tamanho(m: &Malha, rot: &[u16], n: usize) -> (Vec<u16>, usize) {
    let mut area = vec![0.0f32; n];
    for (i, &r) in rot.iter().enumerate() {
        area[r as usize] += m.area(i);
    }
    let mut ordem: Vec<usize> = (0..n).collect();
    ordem.sort_by(|&a, &b| area[b].total_cmp(&area[a]));
    let usadas = ordem.iter().filter(|&&p| area[p] > 0.0).count().max(1);
    let mut novo = vec![0u16; n];
    for (k, &p) in ordem.iter().enumerate().take(usadas) {
        novo[p] = k as u16;
    }
    (novo, usadas)
}

fn calcular_previa(e: &Estado, ajuste: Ajuste, versao: u64, vales: &ValesProntos) -> Feita {
    match ajuste {
        Ajuste::Suavizar(voltas) => {
            let m = suavizar(&e.modelo(), &e.viz, voltas);
            let viz = m.malha.vizinhanca();
            let grupos = agrupar(&m.malha, &m.rotulo, &viz, m.paleta.len());
            let partes = grupos.g.len();
            let vista = Vista { malha: Arc::new(m.malha), rotulo: Arc::new(m.rotulo), grupos: Arc::new(grupos), paleta: m.paleta };
            Feita { versao, ajuste, vista, partes }
        }
        Ajuste::Dividir { cor, modo, detalhe, escala, angulo, area_min } => {
            let op = bordas::Opcoes { modo, detalhe, escala, angulo, area_min };
            let c = (modo == Modo::Vales).then(|| {
                let mut g = vales.lock().unwrap_or_else(|x| x.into_inner());
                match &*g {
                    Some((m, s, c)) if Arc::ptr_eq(m, &e.malha) && *s == escala => c.clone(),
                    _ => {
                        let c = Arc::new(bordas::vales(&e.malha, escala));
                        *g = Some((e.malha.clone(), escala, c.clone()));
                        c
                    }
                }
            });
            let tris: Vec<u32> = (0..e.rotulo.len() as u32).filter(|&t| e.rotulo[t as usize] == cor as u16).collect();
            let (parte, n) = bordas::detectar_em(&e.malha, &e.viz, &tris, &op, c.as_ref().map(|c| &c[..]));
            let mut area = vec![(0.0f32, 0usize); n];
            for (i, &p) in parte.iter().enumerate() {
                area[p as usize].0 += e.malha.area(tris[i] as usize);
                area[p as usize].1 = p as usize;
            }
            area.sort_by(|a, b| b.0.total_cmp(&a.0));
            // A maior fica com a cor que já tinha; o que passar do limite também.
            let mut paleta = e.paleta.clone();
            let nome = paleta[cor].nome.clone();
            let mut novo = vec![cor as u16; n];
            let cabem = (u16::MAX as usize - paleta.len()).min(2000);
            let mut partes = 1;
            for (k, &(_, p)) in area.iter().enumerate().skip(1).take(cabem) {
                novo[p] = paleta.len() as u16;
                paleta.push(Cor { nome: format!("{nome}.{}", k + 1), rgb: cor_automatica(paleta.len()) });
                partes += 1;
            }
            let mut rot = (*e.rotulo).clone();
            tris.iter().zip(&parte).for_each(|(&t, &p)| rot[t as usize] = novo[p as usize]);
            let grupos = agrupar(&e.malha, &rot, &e.viz, paleta.len());
            let vista = Vista { malha: e.malha.clone(), rotulo: Arc::new(rot), grupos: Arc::new(grupos), paleta };
            Feita { versao, ajuste, vista, partes }
        }
    }
}

/// Dois algarismos significativos, para os controles não mostrarem números quebrados.
fn arred(x: f32) -> f32 {
    if x <= 0.0 {
        return x;
    }
    let e = 10f32.powf(x.log10().floor() - 1.0);
    (x / e).round() * e
}

fn milhar(n: usize) -> String {
    let s = n.to_string();
    let mut r = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            r.push('.');
        }
        r.push(c);
    }
    r
}

/// Número com vírgula, como se escreve em português.
fn virgula(x: f64) -> String {
    format!("{x:.1}").replace('.', ",")
}

fn area_texto(mm2: f32) -> String {
    if mm2 >= 100.0 { format!("{} cm²", virgula(mm2 as f64 / 100.0)) } else { format!("{mm2:.0} mm²") }
}

fn volume_texto(mm3: f64) -> String {
    if mm3 >= 100.0 { format!("{} cm³", virgula(mm3 / 1000.0)) } else { format!("{mm3:.0} mm³") }
}

/// Troca o que o Windows não aceita em nome de arquivo.
fn limpar_nome(s: &str) -> String {
    let s: String = s.chars().map(|c| if c.is_control() || "<>:\"/\\|?*".contains(c) { '-' } else { c }).collect();
    s.trim_end_matches(['.', ' ']).to_string()
}
