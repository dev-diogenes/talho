//! Testes automáticos da janela: a variável TALHO_ROTEIRO traz passos separados por ponto e
//! vírgula. Sem ela, nada aqui faz efeito.

use super::*;
use eframe::egui::{Event, PointerButton};
use talho::corte::Metodo;

#[derive(Default)]
pub(super) struct Roteiro {
    /// Do último para o primeiro.
    passos: Vec<String>,
    eventos: Vec<Event>,
    ctrl: bool,
    mouse: Option<egui::Pos2>,
    /// Quadros a esperar antes do próximo passo.
    espera: u32,
}

impl Roteiro {
    pub(super) fn do_ambiente() -> Self {
        let passos = std::env::var("TALHO_ROTEIRO").map(|r| r.split(';').rev().map(String::from).collect()).unwrap_or_default();
        Roteiro { passos, ..Default::default() }
    }

    pub(super) fn entrada(&mut self, i: &mut egui::RawInput) {
        if self.passos.is_empty() && self.eventos.is_empty() {
            return;
        }
        // O mouse de verdade não pode atrapalhar o teste.
        i.events.retain(|e| !matches!(e, Event::PointerMoved(_) | Event::PointerGone | Event::PointerButton { .. } | Event::ModifiersChanged(_)));
        i.events.push(Event::ModifiersChanged(if self.ctrl { Modifiers::CTRL | Modifiers::COMMAND } else { Modifiers::NONE }));
        i.events.extend(self.mouse.map(Event::PointerMoved));
        if let Some(e) = self.eventos.pop() {
            if let Event::PointerMoved(p) | Event::PointerButton { pos: p, .. } = e {
                self.mouse = Some(p);
            }
            i.events.push(e);
        }
    }
}

impl Talho {
    pub(super) fn passo_roteiro(&mut self, ctx: &egui::Context) {
        if self.roteiro.passos.is_empty() {
            return;
        }
        ctx.request_repaint();
        if self.trabalho.is_some() || self.cor_nova || !self.roteiro.eventos.is_empty() || self.previa.correndo.is_some() {
            self.roteiro.espera = 3;
            return;
        }
        if self.roteiro.espera > 0 {
            self.roteiro.espera -= 1;
            return;
        }
        self.roteiro.espera = 3;
        let p = self.roteiro.passos.pop().unwrap();
        let (n, v) = p.split_once('=').unwrap_or((&p, ""));
        let num = v.parse::<f32>().unwrap_or(0.0);
        let c: Vec<f32> = v.split(',').filter_map(|x| x.parse().ok()).collect();
        match n {
            "foto" => {
                let (tx, rx) = channel();
                let (arq, c) = (v.to_string(), ctx.clone());
                ctx.request_screenshot(move |img| {
                    let [w, h] = img.resolution();
                    let mut b = format!("P6\n{w} {h}\n255\n").into_bytes();
                    b.extend(img.pixels().iter().flat_map(|p| [p.r(), p.g(), p.b()]));
                    let _ = std::fs::write(arq, b);
                    let _ = tx.send(Pronto::Nada);
                    c.request_repaint();
                });
                self.trabalho = Some(Trabalho { nome: "Foto", rx, progresso: Default::default() });
            }
            // Arrasta o botão esquerdo de um ponto a outro da janela: x,y,x2,y2. Com um ponto, clica.
            "mouse" => {
                let (a, b) = (egui::pos2(c[0], c[1]), egui::pos2(c[c.len() - 2], c[c.len() - 1]));
                let mods = if self.roteiro.ctrl { Modifiers::COMMAND | Modifiers::CTRL } else { Modifiers::NONE };
                let botao = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: mods };
                let n = if a == b { 0 } else { 12 };
                let mut ev = vec![Event::PointerMoved(a), botao(a, true)];
                ev.extend((1..=n).map(|i| Event::PointerMoved(a.lerp(b, i as f32 / n as f32))));
                ev.push(botao(b, false));
                ev.reverse();
                self.roteiro.eventos = ev;
            }
            "passar" => self.roteiro.mouse = Some(egui::pos2(c[0], c[1])),
            "ctrl" => self.roteiro.ctrl = num > 0.0,
            "detectar" => {
                self.bordas.detalhe = num;
                self.detectar(ctx);
            }
            "juntar" => {
                self.bordas.area_min = num;
                self.juntar_pequenas(ctx);
            }
            "detalhe" => self.bordas.detalhe = num,
            "vale" => self.bordas.escala = num,
            "minima" => self.bordas.area_min = num,
            "so" => self.so_ativa = num > 0.0,
            "aplicar" => self.aplicar_divisao(),
            "forca" => (self.suave, self.ver_suave) = (num as usize, true),
            "explodir" => self.alternar_explodir(),
            "afastar" => self.afastar = num,
            "ativa" => self.estado.as_mut().unwrap().ativa = num as usize,
            "pincel" => (self.ferramenta, self.raio_pincel, self.parar_bordas) = (Ferramenta::Pincel, num.abs(), num < 0.0),
            "por_dentro" => self.por_dentro = num > 0.0,
            "girar" => self.ferramenta = Ferramenta::Girar,
            "faca" => self.ferramenta = Ferramenta::Faca,
            "pino" => self.ferramenta = Ferramenta::Pino,
            "desfazer" => self.desfazer(false),
            "refazer" => self.desfazer(true),
            "altura" => {
                self.altura = num;
                self.redimensionar(ctx);
            }
            "modelo" => self.ver_pecas = false,
            "pecas" => self.ver_pecas = true,
            "areas" => {
                let e = self.estado.as_ref().unwrap();
                let a = e.modelo().areas();
                let t: String = e.paleta.iter().zip(a).map(|(c, a)| format!("{} {a:.0}\n", c.nome)).collect();
                let _ = std::fs::write(v, t);
            }
            "suavizar" => self.alisar(ctx),
            "dividir" => self.dividir(ctx),
            "metodo" => self.corte.metodo = if v == "encaixe" { Metodo::Encaixe } else { Metodo::Pelicula },
            // inclinação, giro e altura do ponto, em mm.
            "plano" => {
                self.por_plano(c[0], c[1]);
                if let (Some(z), Some(p)) = (c.get(2), &mut self.plano) {
                    p.ponto.z = *z;
                }
            }
            "cortar" => self.cortar_plano(ctx),
            "pinos" => {
                self.pinos.tipo = if v == "solto" { pinos::Tipo::Solto } else { pinos::Tipo::Preso };
                self.criar_pinos(ctx, None);
            }
            "janela" => ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(c[0], c[1]))),
            "clique" => {
                // Posição do primeiro ponto numa face de corte, para testar o pino por clique.
                let e = self.estado.as_ref().unwrap();
                let i = num as usize;
                let d = &e.pecas[i].d;
                let t = (0..d.p.classe.len()).filter(|&t| d.p.classe[t] != corte::PELE).max_by(|&a, &b| d.p.malha.area(a).total_cmp(&d.p.malha.area(b)));
                if let Some(t) = t {
                    let p = d.p.malha.centro_tri(t);
                    self.criar_pinos(ctx, Some((i, t as u32, p)));
                }
            }
            "cor" => {
                let k = self.estado.as_ref().unwrap().ativa;
                self.estado.as_mut().unwrap().paleta[k].rgb = [c[0] as u8, c[1] as u8, c[2] as u8];
                self.cor_nova = true;
            }
            "giro" => self.camera.giro = num,
            "inclina" => self.camera.inclina = num,
            "zoom" => self.camera.dist *= num,
            "stl" => self.exportar(ctx, true, Some(PathBuf::from(v))),
            "3mf" => self.exportar(ctx, false, Some(PathBuf::from(v))),
            "msg" | "relogio" => {
                use std::io::Write;
                if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(v) {
                    let t = ctx.input(|i| i.time);
                    let _ = writeln!(f, "{}", if n == "msg" { self.mensagem.0.clone() } else { format!("{t:.3} s") });
                }
            }
            "sair" => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            _ => {}
        }
    }
}
