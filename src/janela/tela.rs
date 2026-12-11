//! Vista 3D: câmera, cliques, foco com Ctrl, vista explodida e desenho.

use super::*;
use crate::gpu::{Cena, MalhaGpu};
use eframe::egui::{Align2, FontId, PointerButton, Pos2, Stroke};
use eframe::{egui_glow, glow};
use std::collections::HashMap;
use std::ops::Range;

/// O que já está na placa de vídeo.
pub(super) struct Grafico {
    pintor: Pintor,
    /// Com a malha e os grupos que foram enviados, para saber quando mudam.
    modelo: Option<(MalhaGpu, Arc<Malha>, Arc<Grupos>)>,
    /// Tons usados na última pintura enviada.
    tons: Vec<[u8; 4]>,
    pecas: HashMap<u64, MalhaGpu>,
}

impl Grafico {
    pub(super) fn novo(pintor: Pintor) -> Self {
        Grafico { pintor, modelo: None, tons: vec![], pecas: HashMap::new() }
    }
}

enum Qual {
    Modelo,
    Peca(u64),
}

/// Um desenho do quadro: triângulos ou linhas de uma faixa, num deslocamento.
struct Item {
    qual: Qual,
    desloca: Vec3,
    tris: Vec<(Range<u32>, Option<[u8; 3]>)>,
    linhas: Option<(Range<u32>, bool)>,
    alerta: bool,
    plano: bool,
}

const TINTA: [f32; 4] = [0.09, 0.09, 0.11, 1.0];

impl Talho {
    /// Deslocamento de uma parte na vista explodida.
    fn desvio(&self, centro: Vec3, meio: Vec3) -> Vec3 {
        (centro - meio) * self.afastamento()
    }

    /// Triângulo do modelo sob o raio, com as regiões afastadas ou não. O ponto volta na
    /// posição original.
    fn tocar_modelo(&self, o: Vec3, d: Vec3, meio: Vec3) -> Option<(u32, Vec3)> {
        let e = self.estado.as_ref()?;
        if self.afastamento() == 0.0 {
            return e.bvh.raio(&e.malha, o, d, 0.0, f32::INFINITY).map(|t| (t.tri, o + d * t.t));
        }
        let g = &self.vista.as_ref()?.grupos;
        g.g.iter()
            .enumerate()
            .filter_map(|(r, x)| {
                let o = o - self.desvio(x.centro, meio);
                passa(o, d, x.centro, x.raio).then(|| e.bvh.raio_em(&e.malha, o, d, 0.0, f32::INFINITY, |t| g.reg[t as usize] == r as u32))?.map(|t| (t.t, t.tri, o + d * t.t))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|x| (x.1, x.2))
    }

    /// Peça sob o raio: índice, triângulo e ponto na posição original.
    fn tocar_peca(&self, o: Vec3, d: Vec3, meio: Vec3) -> Option<(usize, u32, Vec3)> {
        let e = self.estado.as_ref()?;
        e.pecas
            .iter()
            .enumerate()
            .filter(|(_, p)| p.visivel)
            .filter_map(|(i, p)| {
                let o = o - self.desvio(p.d.centro, meio);
                passa(o, d, p.d.centro, p.d.raio).then(|| p.d.bvh.raio(&p.d.p.malha, o, d, 0.0, f32::INFINITY))?.map(|t| (t.t, i, t.tri, o + d * t.t))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|x| (x.1, x.2, x.3))
    }

    pub(super) fn tela(&mut self, ui: &mut egui::Ui, frame: &eframe::Frame) {
        let (rect, r) = ui.allocate_exact_size(ui.available_size(), egui::Sense::click_and_drag());
        fundo(ui, rect);
        let Some(e) = self.estado.clone() else {
            ui.painter().text(rect.center(), Align2::CENTER_CENTER, "Arraste um STL, OBJ ou 3MF para cá", FontId::proportional(20.0), Color32::from_gray(90));
            return;
        };
        let aspecto = (rect.width() / rect.height()).max(0.01);
        let no_mundo = |c: &Camera, p: Pos2| {
            let q = (p - rect.center()) / rect.size() * 2.0;
            c.raio(Vec2::new(q.x, -q.y), aspecto)
        };
        let (a, b) = e.malha.limites();
        let (meio, tamanho) = ((a + b) * 0.5, b - a);
        let ver = self.ver_pecas && !e.pecas.is_empty();
        let livre = self.trabalho.is_none();
        let (ctrl, shift) = ui.input(|i| (i.modifiers.command, i.modifiers.shift));
        let previa = self.so_ativa || self.ver_suave;
        let pinta = livre && !ver && !ctrl && !previa;
        let faca = self.ferramenta == Ferramenta::Faca && livre && !ctrl;

        // Pincel.
        let sobre = match r.hover_pos().or(self.pintando.and(ui.input(|i| i.pointer.latest_pos()))) {
            Some(p) if pinta && self.ferramenta == Ferramenta::Pincel => {
                let (o, d) = no_mundo(&self.camera, p);
                self.tocar_modelo(o, d, meio)
            }
            _ => None,
        };
        let (apertou, segura) = ui.input(|i| (i.pointer.primary_pressed(), i.pointer.primary_down()));
        if sobre.is_some() && apertou && r.contains_pointer() {
            self.guardar();
            self.pintando = sobre.map(|s| s.0);
        }
        if self.pintando.is_some() {
            if !segura {
                self.soltar_pincel();
            } else if let Some((t, p)) = sobre {
                self.pintando = Some(t);
                self.pincelar(t, p);
            }
        } else if faca && r.dragged_by(PointerButton::Primary) && !shift {
            let p = r.interact_pointer_pos().unwrap_or_default();
            let ini = self.risco.map_or(ui.input(|i| i.pointer.press_origin()).unwrap_or(p), |x| x[0]);
            self.risco = Some([ini, p]);
        } else {
            let d = r.drag_delta();
            let (dir_, esq) = (r.dragged_by(PointerButton::Secondary), r.dragged_by(PointerButton::Primary));
            if r.dragged_by(PointerButton::Middle) || (shift && (dir_ || esq)) {
                let k = self.camera.dist * (Camera::ABERTURA * 0.5).tan() * 2.0 / rect.height();
                let (dir, cima, _) = self.camera.eixos();
                self.camera.alvo += (cima * d.y - dir * d.x) * k;
            } else if dir_ || esq {
                self.camera.giro -= d.x * 0.008;
                self.camera.inclina = (self.camera.inclina + d.y * 0.008).clamp(-1.55, 1.55);
            }
        }
        if let (Some([p, q]), true) = (self.risco, r.drag_stopped()) {
            self.risco = None;
            self.riscar(no_mundo(&self.camera, p), no_mundo(&self.camera, q), no_mundo(&self.camera, p.lerp(q, 0.5)), p.distance(q) > 12.0, ver, meio);
        }
        if let (true, Some(p)) = (r.clicked() && livre, r.interact_pointer_pos()) {
            let (o, d) = no_mundo(&self.camera, p);
            self.clicar(ui.ctx(), o, d, meio, ver, ctrl, previa);
        }
        if r.hovered() {
            let (z, pinca) = ui.input(|i| (i.smooth_scroll_delta().y, i.zoom_delta()));
            // Com Ctrl a roda chega como "pinça".
            let k = if pinca != 1.0 { 1.0 / pinca } else { (-z * 0.0022).exp() };
            self.camera.dist = (self.camera.dist * k).clamp(0.5, 20_000.0);
        }

        // Com Ctrl, só o que estiver sob o mouse (ou na linha da lista) fica na tela.
        if !ctrl {
            self.foco = None;
        } else if let Some(f) = self.foco_lista {
            self.foco = Some(f);
        } else if !r.dragged() {
            self.foco = r.hover_pos().and_then(|p| {
                let (o, d) = no_mundo(&self.camera, p);
                if ver {
                    self.tocar_peca(o, d, meio).map(|x| Foco::Peca(x.0))
                } else if previa {
                    None
                } else {
                    let t = self.tocar_modelo(o, d, meio)?.0;
                    Some(Foco::Grupo(self.vista.as_ref()?.grupos.reg[t as usize] as usize))
                }
            });
        }
        // A prévia pode ter mudado de grupos; o foco do Ctrl só vale na pintura atual.
        let foco = self.foco.filter(|f| matches!(f, Foco::Peca(_)) == ver);

        self.enviar(frame);
        let itens = if ver { self.itens_pecas(&e, foco, ctrl, meio) } else { self.itens_modelo(foco, ctrl, meio) };
        let mut plano = [0.0; 4];
        let mut folha = None;
        if let Some(pl) = &self.plano {
            let n = pl.normal();
            plano = n.extend(n.dot(pl.ponto)).to_array();
            let c = meio + n * n.dot(pl.ponto - meio);
            let (x, y) = (n.any_orthonormal_vector(), n.cross(n.any_orthonormal_vector()));
            let t = tamanho.length() * 0.42;
            folha = Some([c + (x + y) * t, c + (y - x) * t, c - (x + y) * t, c + (x - y) * t]);
        }
        let c = &self.camera;
        let cena = Cena {
            vp: c.matriz(aspecto),
            olho: c.olho(),
            cima: c.eixos().1,
            pincel: sobre.map_or([0.0; 4], |(_, p)| p.extend(self.raio_pincel).to_array()),
        };
        let g = self.gl.clone();
        ui.painter().add(egui::PaintCallback {
            rect,
            callback: Arc::new(egui_glow::CallbackFn::new(move |info, p| {
                let v = info.viewport_in_pixels();
                desenhar(&g.lock().unwrap(), p.gl(), &cena, &itens, folha, plano, [v.width_px as f32, v.height_px as f32], info.pixels_per_point);
            })),
        });
        self.legendas(ui, rect, r.hover_pos(), foco, &e, tamanho);
    }

    /// Define o plano pela linha riscada; um clique sem arrastar passa o plano por ali.
    fn riscar(&mut self, a: (Vec3, Vec3), b: (Vec3, Vec3), m: (Vec3, Vec3), linha: bool, ver: bool, meio: Vec3) {
        let ponto = if ver { self.tocar_peca(m.0, m.1, meio).map(|x| x.2) } else { self.tocar_modelo(m.0, m.1, meio).map(|x| x.1) };
        if linha {
            if let Some(n) = a.1.cross(b.1).try_normalize() {
                self.plano = Some(PlanoTela::de(n, ponto.unwrap_or(m.0 + m.1 * self.camera.dist)));
            }
        } else if let (Some(p), Some(pl)) = (ponto, &mut self.plano) {
            pl.ponto = p;
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn clicar(&mut self, ctx: &egui::Context, o: Vec3, d: Vec3, meio: Vec3, ver: bool, ctrl: bool, previa: bool) {
        if ver {
            let t = self.tocar_peca(o, d, meio);
            match (self.ferramenta, t) {
                (Ferramenta::Pino, Some(t)) if !ctrl => self.criar_pinos(ctx, Some(t)),
                (_, t) => self.escolhida = t.map(|t| self.estado.as_ref().unwrap().pecas[t.0].d.id).filter(|id| self.escolhida != Some(*id)),
            }
            return;
        }
        let Some((t, _)) = self.tocar_modelo(o, d, meio).filter(|_| !previa) else { return };
        if ctrl {
            // Ctrl+clique pega a cor da peça.
            let e = self.estado.as_mut().unwrap();
            e.ativa = e.rotulo[t as usize] as usize;
        } else if self.ferramenta == Ferramenta::Balde {
            self.balde(t);
        }
    }

    fn itens_modelo(&self, foco: Option<Foco>, ctrl: bool, meio: Vec3) -> Vec<Item> {
        let previa = self.na_previa();
        let Some(v) = previa.map(|f| &f.vista).or(self.vista.as_ref()) else { return vec![] };
        let g = &v.grupos;
        let k = self.afastamento();
        // Na prévia de uma cor só ela aparece, já com as partes novas.
        let mostra = |x: &talho::grupos::Grupo, r: usize| match (previa, foco) {
            (Some(Feita { ajuste: Ajuste::Dividir { cor, .. }, .. }), _) => {
                x.cor as usize == *cor || x.cor as usize >= self.estado.as_ref().map_or(0, |e| e.paleta.len())
            }
            (None, None) if self.so_ativa => x.cor as usize == self.estado.as_ref().map_or(0, |e| e.ativa),
            (_, Some(Foco::Grupo(f))) => f == r,
            (_, Some(Foco::Cor(c))) => c == x.cor,
            _ => true,
        };
        let so = foco.is_some() || self.so_ativa;
        let linhas = ctrl || previa.is_some() || so;
        let plano = self.plano.is_some();
        if !so && k == 0.0 {
            let l = linhas.then(|| (0..g.linhas.len() as u32, false));
            return vec![Item { qual: Qual::Modelo, desloca: Vec3::ZERO, tris: vec![(0..g.ordem.len() as u32, None)], linhas: l, alerta: true, plano }];
        }
        g.g.iter()
            .enumerate()
            .filter(|(r, x)| mostra(x, *r))
            .map(|(_, x)| Item {
                qual: Qual::Modelo,
                desloca: self.desvio(x.centro, meio),
                tris: vec![(x.tris.clone(), None)],
                linhas: linhas.then(|| (x.linhas.clone(), so)),
                alerta: false,
                plano,
            })
            .collect()
    }

    fn itens_pecas(&self, e: &Estado, foco: Option<Foco>, ctrl: bool, meio: Vec3) -> Vec<Item> {
        let alvos = self.alvos();
        e.pecas
            .iter()
            .enumerate()
            .filter(|(i, p)| match foco {
                Some(Foco::Peca(f)) => f == *i,
                _ => p.visivel,
            })
            .map(|(i, p)| {
                let d = &p.d;
                let cor = e.paleta[d.p.cor as usize].rgb;
                // As faces de corte saem mais claras, para se ver onde a peça encosta.
                let clara = cor.map(|c| (c as f32 * 0.55 + 255.0 * 0.45) as u8);
                let n = d.tris.len() as u32;
                let so = foco.is_some() || self.escolhida == Some(d.id);
                Item {
                    qual: Qual::Peca(d.id),
                    desloca: self.desvio(d.centro, meio),
                    tris: vec![(0..d.pele, Some(cor)), (d.pele..n, Some(clara))],
                    linhas: (ctrl || so).then(|| (0..d.linhas.len() as u32, so)),
                    alerta: true,
                    plano: self.plano.is_some() && alvos[i],
                }
            })
            .collect()
    }

    fn legendas(&self, ui: &egui::Ui, rect: egui::Rect, mouse: Option<Pos2>, foco: Option<Foco>, e: &Estado, t: Vec3) {
        let p = ui.painter_at(rect);
        let s = format!("{:.1} × {:.1} × {:.1} mm", t.x, t.y, t.z).replace('.', ",");
        p.text(rect.right_bottom() - egui::vec2(12.0, 10.0), Align2::RIGHT_BOTTOM, s, FontId::proportional(13.0), Color32::from_gray(70));
        if let Some([a, b]) = self.risco {
            p.line_segment([a, b], Stroke::new(4.0, Color32::WHITE));
            p.line_segment([a, b], Stroke::new(2.0, DESTAQUE));
        }
        // Nome e tamanho da peça em foco, ao lado do mouse ou no canto.
        let texto = match foco {
            Some(Foco::Grupo(r)) => self.vista.as_ref().and_then(|v| v.grupos.g.get(r)).map(|g| format!("{}   {}", e.paleta[g.cor as usize].nome, area_texto(g.area))),
            Some(Foco::Cor(c)) => self.vista.as_ref().map(|v| format!("{}   {}", e.paleta[c as usize].nome, area_texto(v.grupos.area_cor[c as usize]))),
            Some(Foco::Peca(i)) => e.pecas.get(i).map(|p| format!("{}   {}", p.nome, volume_texto(p.d.p.volume))),
            None => None,
        };
        let Some(texto) = texto else { return };
        let g = p.layout_no_wrap(texto, FontId::proportional(14.0), Color32::WHITE);
        let caixa = g.size() + egui::vec2(16.0, 10.0);
        let onde = mouse.map_or(rect.left_top() + egui::vec2(14.0, 14.0), |m| m + egui::vec2(18.0, 18.0));
        let onde = onde.min(rect.right_bottom() - caixa - egui::vec2(6.0, 6.0));
        p.rect_filled(egui::Rect::from_min_size(onde, caixa), 6.0, Color32::from_rgba_unmultiplied(30, 30, 34, 225));
        p.galley(onde + egui::vec2(8.0, 5.0), g, Color32::WHITE);
    }

    /// Manda à placa de vídeo só o que mudou.
    fn enviar(&mut self, frame: &eframe::Frame) {
        let (Some(gl), Some(e)) = (frame.gl(), &self.estado) else { return };
        let gl: &glow::Context = gl;
        let Some(v) = self.na_previa().map(|f| &f.vista).or(self.vista.as_ref()) else { return };
        let mut trava = self.gl.lock().unwrap();
        let g = &mut *trava;
        let mut falha = None;
        let em_ordem = || -> Vec<[u32; 3]> { v.grupos.ordem.iter().map(|&t| v.malha.t[t as usize]).collect() };
        // No meio de um traço a pintura está à frente da vista; a ordem ainda é a mesma.
        let rotulo = if self.pintando.is_some() { &e.rotulo } else { &v.rotulo };
        let mut pintar = self.pintando.is_some() && self.cor_nova;
        match &mut g.modelo {
            Some((m, malha, grupos)) if Arc::ptr_eq(malha, &v.malha) => {
                if !Arc::ptr_eq(grupos, &v.grupos) {
                    m.trocar(gl, &em_ordem(), &v.grupos.linhas);
                    *grupos = v.grupos.clone();
                    pintar = true;
                }
            }
            x => {
                if let Some((m, _, _)) = x.take() {
                    m.apagar(gl);
                }
                match MalhaGpu::nova(gl, &v.malha.v, &em_ordem(), &v.grupos.linhas, true) {
                    Ok(m) => *x = Some((m, v.malha.clone(), v.grupos.clone())),
                    Err(s) => falha = Some(s),
                }
                pintar = true;
            }
        }
        let tons: Vec<[u8; 4]> = v.paleta.iter().chain(e.paleta.iter().skip(v.paleta.len())).map(|c| [c.rgb[0], c.rgb[1], c.rgb[2], 255]).collect();
        if let (true, Some((m, _, _))) = (pintar || tons != g.tons, &g.modelo) {
            let cores: Vec<[u8; 4]> = v.grupos.ordem.iter().map(|&t| tons[rotulo[t as usize] as usize]).collect();
            m.pintar(gl, &cores);
            g.tons = tons;
        }
        let usadas: std::collections::HashSet<u64> = e.pecas.iter().map(|p| p.d.id).collect();
        let fora: Vec<u64> = g.pecas.keys().filter(|k| !usadas.contains(k)).copied().collect();
        for k in fora {
            g.pecas.remove(&k).unwrap().apagar(gl);
        }
        for p in &e.pecas {
            if let std::collections::hash_map::Entry::Vacant(x) = g.pecas.entry(p.d.id) {
                match MalhaGpu::nova(gl, &p.d.p.malha.v, &p.d.tris, &p.d.linhas, false) {
                    Ok(m) => {
                        x.insert(m);
                    }
                    Err(s) => falha = Some(s),
                }
            }
        }
        drop(trava);
        if let Some(x) = falha {
            self.mensagem = (format!("A placa de vídeo recusou o modelo: {x}"), true);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn desenhar(g: &Grafico, gl: &glow::Context, cena: &Cena, itens: &[Item], folha: Option<[Vec3; 4]>, plano: [f32; 4], tela: [f32; 2], escala: f32) {
    let p = &g.pintor;
    p.iniciar(gl, cena, tela);
    let malha = |q: &Qual| match q {
        Qual::Modelo => g.modelo.as_ref().map(|m| &m.0),
        Qual::Peca(id) => g.pecas.get(id),
    };
    for i in itens {
        let Some(m) = malha(&i.qual) else { continue };
        for (faixa, cor) in i.tris.iter().filter(|f| !f.0.is_empty()) {
            p.solido(gl, m, faixa, i.desloca, *cor, i.alerta, if i.plano { plano } else { [0.0; 4] });
        }
    }
    for i in itens {
        if let (Some(m), Some((faixa, atras))) = (malha(&i.qual), &i.linhas) {
            p.linhas(gl, m, faixa, i.desloca, TINTA, (0.9 * escala).max(0.7), *atras);
        }
    }
    if let Some(q) = &folha {
        p.folha(gl, q, [0.69, 0.31, 0.17, 0.20]);
    }
    p.terminar(gl);
}

/// A linha do raio passa pela esfera?
fn passa(o: Vec3, d: Vec3, centro: Vec3, raio: f32) -> bool {
    let v = centro - o;
    (v - d * v.dot(d)).length_squared() <= raio * raio * 1.001
}

fn fundo(ui: &egui::Ui, r: egui::Rect) {
    let mut m = egui::Mesh::default();
    let (a, b) = (Color32::from_rgb(226, 227, 228), Color32::from_rgb(188, 191, 194));
    m.colored_vertex(r.left_top(), a);
    m.colored_vertex(r.right_top(), a);
    m.colored_vertex(r.right_bottom(), b);
    m.colored_vertex(r.left_bottom(), b);
    m.add_triangle(0, 1, 2);
    m.add_triangle(0, 2, 3);
    ui.painter().add(m);
}
