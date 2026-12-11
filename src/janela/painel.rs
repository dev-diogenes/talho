//! Barra de cima, rodapé e painel de etapas.

use super::*;
use eframe::egui::{Button, DragValue, RichText, Slider};
use talho::corte::Metodo;
use talho::pinos::Tipo;

impl Talho {
    pub(super) fn barra(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let livre = self.trabalho.is_none();
        let tem = self.estado.is_some();
        ui.horizontal(|ui| {
            if ui.add_enabled(livre, Button::new("Abrir…")).on_hover_text("Ctrl+O").clicked() {
                self.escolher_arquivo(&ctx);
            }
            if ui.add_enabled(livre && tem, Button::new("Salvar pintado…")).on_hover_text("3MF com as cores, para continuar depois (Ctrl+S)").clicked() {
                self.salvar_projeto(&ctx);
            }
            ui.separator();
            if ui.add_enabled(livre && !self.antes.is_empty(), Button::new("Desfazer")).on_hover_text("Ctrl+Z").clicked() {
                self.desfazer(false);
            }
            if ui.add_enabled(livre && !self.depois.is_empty(), Button::new("Refazer")).on_hover_text("Ctrl+Y").clicked() {
                self.desfazer(true);
            }
            ui.separator();
            if ui.add_enabled(tem, Button::new("Enquadrar")).clicked() {
                self.enquadrar();
            }
            if !tem {
                return;
            }
            let ligado = self.explodido[self.ver_pecas as usize];
            if ui.add(Button::selectable(ligado, "Explodir")).on_hover_text("Afasta as partes para ver cada uma. Dá para pintar assim também. (tecla E)").clicked() {
                self.alternar_explodir();
            }
            if ligado {
                ui.add(Slider::new(&mut self.afastar, 0.05..=1.5).show_value(false)).on_hover_text("Distância entre as partes");
            }
            if self.estado.as_ref().is_some_and(|e| !e.pecas.is_empty()) {
                ui.separator();
                for (v, nome) in [(false, "Modelo"), (true, "Peças")] {
                    if ui.add(Button::selectable(self.ver_pecas == v, nome)).clicked() && self.ver_pecas != v {
                        (self.ver_pecas, self.plano) = (v, None);
                        self.enquadrar();
                    }
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.weak("Segure Ctrl para ver as linhas de cada peça");
            });
        });
    }

    pub(super) fn rodape(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            if let Some(t) = &self.trabalho {
                ui.spinner();
                let p = t.progresso.load(Ordering::Relaxed);
                ui.label(if p > 0 { format!("{}… {}%", t.nome, p / 10) } else { format!("{}…", t.nome) });
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
            } else if self.previa.correndo.is_some() {
                ui.spinner();
                ui.label("Calculando a prévia…");
            } else if self.mensagem.1 {
                ui.colored_label(AVISO, &self.mensagem.0);
            } else {
                ui.label(&self.mensagem.0);
            }
        });
    }

    pub(super) fn painel(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let livre = self.trabalho.is_none();
        ui.add_enabled_ui(livre, |ui| {
            etapa(ui, "Tamanho", |ui| {
                ui.horizontal(|ui| {
                    ui.label("Altura");
                    let r = ui.add(DragValue::new(&mut self.altura).range(1.0..=2000.0).speed(0.5).max_decimals(1).suffix(" mm"));
                    if (r.drag_stopped() || r.lost_focus()) && livre {
                        self.redimensionar(&ctx);
                    }
                });
            });
            etapa(ui, "1. Cores e regiões", |ui| self.etapa_cores(ui, &ctx, livre));
            etapa(ui, "2. Achar bordas", |ui| self.etapa_bordas(ui, &ctx));
            etapa(ui, "3. Suavizar a fronteira", |ui| self.etapa_suavizar(ui, &ctx));
            etapa(ui, "4. Dividir pela cor", |ui| self.etapa_dividir(ui, &ctx));
            etapa(ui, "5. Cortar com plano", |ui| self.etapa_plano(ui, &ctx));
            if self.estado.as_ref().is_some_and(|e| !e.pecas.is_empty()) {
                etapa(ui, "6. Pinos", |ui| self.etapa_pinos(ui, &ctx));
                etapa(ui, "7. Peças", |ui| self.lista_pecas(ui, &ctx));
            }
        });
        ui.add_space(12.0);
    }

    fn etapa_cores(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, livre: bool) {
        self.lista_cores(ui);
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            for (f, nome, dica) in [
                (Ferramenta::Girar, "Girar", "Tecla 1. O botão direito sempre gira."),
                (Ferramenta::Balde, "Balde", "Tecla 2. Pinta a região inteira com a cor escolhida."),
                (Ferramenta::Pincel, "Pincel", "Tecla 3. Pinta por onde passar."),
            ] {
                ui.selectable_value(&mut self.ferramenta, f, nome).on_hover_text(dica);
            }
        });
        if self.ferramenta == Ferramenta::Pincel {
            ui.add(Slider::new(&mut self.raio_pincel, 0.2..=(self.altura * 0.25).max(1.0)).logarithmic(true).max_decimals(1).suffix(" mm").text("Raio"));
            ui.checkbox(&mut self.parar_bordas, "Não atravessar bordas").on_hover_text("A tinta para nos vales da superfície.");
            if self.parar_bordas && self.vales.is_none() && livre {
                if let Some(e) = self.estado.clone() {
                    let esc = self.bordas.escala;
                    self.iniciar(ctx, "Procurando bordas", move |_| Pronto::Vales(bordas::vales(&e.malha, esc)));
                }
            }
        }
        if matches!(self.ferramenta, Ferramenta::Pincel | Ferramenta::Balde) {
            ui.horizontal(|ui| {
                ui.checkbox(&mut self.por_dentro, "Pintar também por dentro")
                    .on_hover_text("A cor chega às dobras que não dão para ver e ao outro lado de paredes finas, como tecido e fita.");
                if self.por_dentro {
                    ui.add(DragValue::new(&mut self.parede).range(0.1..=20.0).speed(0.05).max_decimals(1).suffix(" mm"))
                        .on_hover_text("Espessura máxima da parede em que a cor passa para o outro lado.");
                }
            });
        }
    }

    fn lista_cores(&mut self, ui: &mut egui::Ui) {
        let Some(e) = self.estado.as_mut() else { return };
        // Da maior para a menor. As sem uso somem da lista, menos a escolhida.
        let area = |i: usize| self.vista.as_ref().and_then(|v| v.grupos.area_cor.get(i)).copied().unwrap_or(0.0);
        let mut ordem: Vec<usize> = (0..e.paleta.len()).filter(|&i| area(i) > 0.0 || i == e.ativa).collect();
        ordem.sort_by(|&a, &b| area(b).total_cmp(&area(a)).then(a.cmp(&b)));
        let sem_uso = (0..e.paleta.len()).filter(|&i| area(i) <= 0.0).count();
        let mut mudou = false;
        egui::ScrollArea::vertical().id_salt("cores").max_height(200.0).auto_shrink([false, true]).show(ui, |ui| {
            for i in ordem {
                let r = ui.horizontal(|ui| {
                    mudou |= ui.color_edit_button_srgb(&mut e.paleta[i].rgb).changed();
                    if ui.radio(e.ativa == i, "").clicked() {
                        e.ativa = i;
                    }
                    ui.add(egui::TextEdit::singleline(&mut e.paleta[i].nome).desired_width(118.0));
                    ui.weak(if area(i) > 0.0 { area_texto(area(i)) } else { "sem uso".into() });
                });
                if r.response.contains_pointer() {
                    self.foco_lista = Some(Foco::Cor(i as u16));
                }
            }
        });
        if mudou {
            self.cor_nova = true;
        }
        ui.horizontal(|ui| {
            if ui.button("Nova cor").clicked() {
                self.guardar();
                let e = self.estado.as_mut().unwrap();
                let i = e.paleta.len();
                e.paleta.push(Cor { nome: format!("Cor {}", i + 1), rgb: cor_automatica(i) });
                e.ativa = i;
                self.cor_nova = true;
            }
            if sem_uso > 0 && ui.button(format!("Tirar {sem_uso} sem uso")).on_hover_text("Cores que nenhuma região usa mais.").clicked() {
                self.guardar();
                self.estado.as_mut().unwrap().tirar_sem_uso();
                self.mudou();
            }
        });
    }

    fn etapa_bordas(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.bordas.modo, Modo::Vales, "Figura").on_hover_text("Separa nos vales: roupa, braço, cabelo, base.");
            ui.selectable_value(&mut self.bordas.modo, Modo::Quinas, "Quina viva").on_hover_text("Separa pelo ângulo entre as faces: peças mecânicas.");
        });
        if self.bordas.modo == Modo::Vales {
            ui.add(Slider::new(&mut self.bordas.detalhe, 0.0..=1.0).max_decimals(2).text("Detalhe"));
            let r = ui.add(Slider::new(&mut self.bordas.escala, 0.1..=(self.altura * 0.05).max(0.5)).logarithmic(true).max_decimals(2).suffix(" mm").text("Largura do vale"));
            if r.changed() {
                self.vales = None;
            }
        } else {
            ui.add(Slider::new(&mut self.bordas.angulo, 5.0..=90.0).max_decimals(0).suffix("°").text("Ângulo"));
        }
        ui.add(Slider::new(&mut self.bordas.area_min, 0.1..=(self.altura * self.altura * 0.2).max(1.0)).logarithmic(true).max_decimals(1).suffix(" mm²").text("Parte mínima"));
        let nome = self.estado.as_ref().map(|e| e.paleta[e.ativa].nome.clone()).unwrap_or_default();
        if ui
            .checkbox(&mut self.so_ativa, format!("Só dentro de “{nome}”"))
            .on_hover_text("Mostra só a cor escolhida e, ao vivo, como ela ficaria dividida enquanto você mexe nos controles.")
            .clicked()
            && self.so_ativa
        {
            (self.ver_suave, self.ver_pecas, self.plano) = (false, false, None);
        }
        ui.horizontal(|ui| {
            if !self.so_ativa {
                if ui.button("Achar bordas").clicked() {
                    self.detectar(ctx);
                }
                if ui.button("Juntar pequenas").on_hover_text("Junta às vizinhas tudo o que for menor que a parte mínima, sem mexer no resto.").clicked() {
                    self.juntar_pequenas(ctx);
                }
                return;
            }
            let partes = self.na_previa().map(|f| f.partes);
            let b = Button::new(RichText::new("Aplicar divisão").color(Color32::WHITE)).fill(DESTAQUE);
            if ui.add_enabled(partes.is_some_and(|n| n > 1) && self.previa.correndo.is_none(), b).clicked() {
                self.aplicar_divisao();
            }
            if ui.button("Cancelar").clicked() {
                self.so_ativa = false;
            }
            match partes {
                Some(1) => ui.weak("não se divide"),
                Some(n) => ui.weak(format!("{n} partes")),
                None => ui.spinner(),
            };
        });
        if self.so_ativa {
            ui.weak("Para ver outra peça, escolha a cor dela na lista.");
        }
    }

    fn etapa_suavizar(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.horizontal(|ui| {
            ui.add(Slider::new(&mut self.suave, 1..=40).text("Força"));
            if ui.button("Suavizar").clicked() {
                self.alisar(ctx);
            }
        });
        if ui.checkbox(&mut self.ver_suave, "Ver enquanto ajusto").on_hover_text("Mostra as linhas já suavizadas; nada muda até clicar em Suavizar.").clicked() && self.ver_suave {
            (self.so_ativa, self.ver_pecas, self.plano) = (false, false, None);
        }
    }

    fn etapa_dividir(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.corte.metodo, Metodo::Auto, "Automático").on_hover_text("Escolhe o tipo de corte para cada região.");
            ui.selectable_value(&mut self.corte.metodo, Metodo::Pelicula, "Película").on_hover_text("Corte liso de borda a borda. Para braços, cabeça, roupas.");
            ui.selectable_value(&mut self.corte.metodo, Metodo::Encaixe, "Encaixe").on_hover_text("Peça fina que entra num rebaixo. Para olhos, botões, detalhes.");
        });
        if self.corte.metodo != Metodo::Pelicula {
            ui.add(Slider::new(&mut self.corte.profundidade, 0.4..=10.0).max_decimals(1).suffix(" mm").text("Espessura"));
            ui.add(Slider::new(&mut self.corte.folga, 0.0..=0.6).max_decimals(2).suffix(" mm").text("Folga"));
        }
        ui.add(Slider::new(&mut self.corte.area_min, 0.0..=100.0).logarithmic(true).smallest_positive(0.1).max_decimals(1).suffix(" mm²").text("Ignorar até"))
            .on_hover_text("Manchas menores que isto entram na cor em volta.");
        if principal(ui, true, "Dividir em peças") {
            (self.so_ativa, self.ver_suave) = (false, false);
            self.dividir(ctx);
        }
    }

    fn etapa_plano(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.horizontal(|ui| {
            for (nome, incl, giro, dica) in [
                ("Deitado", 0.0, 0.0, "Separa a parte de cima da de baixo."),
                ("De lado", 90.0, 0.0, "Separa a esquerda da direita."),
                ("De frente", 90.0, 90.0, "Separa a frente das costas."),
            ] {
                if ui.button(nome).on_hover_text(dica).clicked() {
                    (self.so_ativa, self.ver_suave) = (false, false);
                    self.por_plano(incl, giro);
                }
            }
            let faca = self.ferramenta == Ferramenta::Faca;
            if ui.add(Button::selectable(faca, "Riscar")).on_hover_text("Arraste sobre o modelo: o corte segue a linha que você riscar.").clicked() {
                (self.so_ativa, self.ver_suave) = (false, false);
                self.ferramenta = if faca { Ferramenta::Girar } else { Ferramenta::Faca };
                self.ver_pecas = self.estado.as_ref().is_some_and(|e| !e.pecas.is_empty());
            }
        });
        let Some(mut pl) = self.plano else {
            if self.ferramenta == Ferramenta::Faca {
                ui.weak("Arraste uma linha sobre o modelo.");
            }
            return;
        };
        let e = self.estado.as_ref().unwrap();
        let (a, b) = e.malha.limites();
        let centro = (a + b) * 0.5;
        let alcance = (b - a).length() * 0.5;
        let n = pl.normal();
        let antes = n.dot(pl.ponto - centro);
        let mut pos = antes;
        ui.add(Slider::new(&mut pos, -alcance..=alcance).max_decimals(1).suffix(" mm").text("Posição"));
        pl.ponto += n * (pos - antes);
        ui.add(Slider::new(&mut pl.inclina, 0.0..=90.0).max_decimals(0).suffix("°").text("Inclinação"));
        ui.add(Slider::new(&mut pl.giro, -180.0..=180.0).max_decimals(0).suffix("°").text("Giro")).on_hover_text("Para que lado o plano se inclina.");
        self.plano = Some(pl);
        let alvos: Vec<&PecaTela> = e.pecas.iter().zip(self.alvos()).filter(|x| x.1).map(|x| x.0).collect();
        let (texto, pode) = match (e.pecas.is_empty(), &alvos[..]) {
            (true, _) => ("Cortar o modelo inteiro".to_string(), true),
            (_, []) => ("Nenhuma peça marcada".to_string(), false),
            (_, [p]) => (format!("Cortar “{}”", p.nome), true),
            (_, v) => (format!("Cortar as {} peças marcadas", v.len()), true),
        };
        let varias = alvos.len() > 1;
        if principal(ui, pode, &texto) {
            self.cortar_plano(ctx);
        }
        if ui.button("Cancelar corte").clicked() {
            self.plano = None;
            if self.ferramenta == Ferramenta::Faca {
                self.ferramenta = Ferramenta::Girar;
            }
        }
        if varias {
            ui.weak("Para cortar só uma, clique nela no modelo.");
        }
    }

    fn etapa_pinos(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.pinos.tipo, Tipo::Preso, "Pino e furo").on_hover_text("O pino sai de uma peça e entra na outra.");
            ui.selectable_value(&mut self.pinos.tipo, Tipo::Solto, "Pino solto").on_hover_text("Furo nas duas peças e um pino para imprimir à parte: as faces de corte ficam planas na mesa.");
        });
        ui.horizontal(|ui| {
            ui.label("Diâmetro");
            ui.checkbox(&mut self.pino_auto, "automático").on_hover_text("De 2 a 6 mm, conforme o tamanho da junta.");
            if !self.pino_auto {
                ui.add(DragValue::new(&mut self.pinos.diametro).range(1.0..=30.0).speed(0.05).max_decimals(1).suffix(" mm"));
            }
        });
        ui.add(Slider::new(&mut self.pinos.folga, 0.0..=1.0).max_decimals(2).suffix(" mm").text("Folga")).on_hover_text("Quanto o furo é maior que o pino, no diâmetro.");
        ui.horizontal(|ui| {
            ui.label("Por junta");
            ui.selectable_value(&mut self.pinos.por_junta, 1, "1");
            ui.selectable_value(&mut self.pinos.por_junta, 2, "até 2").on_hover_text("Dois pinos impedem a peça de girar.");
        });
        ui.checkbox(&mut self.pinos.travar, "Pino único não gira").on_hover_text("Quando só cabe um, ele ganha um lado reto.");
        ui.horizontal(|ui| {
            let b = Button::new(RichText::new("Criar pinos").color(Color32::WHITE).strong()).fill(DESTAQUE);
            if ui.add(b).on_hover_text("Em todas as juntas das peças marcadas.").clicked() {
                self.ver_pecas = true;
                self.criar_pinos(ctx, None);
            }
            let clique = self.ferramenta == Ferramenta::Pino;
            if ui.add(Button::selectable(clique, "Pôr com clique")).on_hover_text("Clique numa face de corte para escolher o lugar.").clicked() {
                self.ferramenta = if clique { Ferramenta::Girar } else { Ferramenta::Pino };
                (self.ver_pecas, self.plano) = (true, None);
                self.explodido[1] = true;
            }
        });
    }

    fn lista_pecas(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let e = self.estado.as_mut().unwrap();
        ui.horizontal(|ui| {
            if ui.button("Marcar todas").clicked() {
                e.pecas.iter_mut().for_each(|p| p.visivel = true);
            }
            if ui.button("Desmarcar todas").clicked() {
                e.pecas.iter_mut().for_each(|p| p.visivel = false);
            }
        });
        egui::ScrollArea::vertical().id_salt("pecas").max_height(280.0).auto_shrink([false, true]).show(ui, |ui| {
            for (i, p) in e.pecas.iter_mut().enumerate() {
                let r = ui.horizontal(|ui| {
                    ui.checkbox(&mut p.visivel, "");
                    let [r, g, b] = e.paleta[p.d.p.cor as usize].rgb;
                    let (q, _) = ui.allocate_exact_size(egui::vec2(14.0, 14.0), egui::Sense::hover());
                    ui.painter().rect_filled(q, 3.0, Color32::from_rgb(r, g, b));
                    let esta = self.escolhida == Some(p.d.id);
                    if ui.selectable_label(esta, &p.nome).clicked() {
                        self.escolhida = if esta { None } else { Some(p.d.id) };
                    }
                    ui.weak(volume_texto(p.d.p.volume));
                    if p.d.p.metodo == Metodo::Encaixe {
                        ui.weak("encaixe");
                    }
                    if p.d.ruim() {
                        ui.colored_label(AVISO, "conferir").on_hover_text("A peça ficou aberta ou virada do avesso. Tente o outro tipo de corte.");
                    }
                });
                if r.response.contains_pointer() {
                    self.foco_lista = Some(Foco::Peca(i));
                }
            }
        });
        let n = e.pecas.iter().filter(|p| p.visivel).count();
        ui.checkbox(&mut self.juntar_cor, "Um arquivo por cor").on_hover_text("Junta as peças da mesma cor ao exportar.");
        ui.horizontal(|ui| {
            if ui.add_enabled(n > 0, Button::new("Exportar STL…")).on_hover_text("Um STL por peça marcada.").clicked() {
                self.exportar(ctx, true, None);
            }
            if ui.add_enabled(n > 0, Button::new("Exportar 3MF…")).on_hover_text("Um arquivo só, com as peças separadas e coloridas.").clicked() {
                self.exportar(ctx, false, None);
            }
        });
    }
}

pub(super) fn estilo(ctx: &egui::Context) {
    ctx.set_theme(egui::Theme::Light);
    ctx.all_styles_mut(|s| {
        s.spacing.item_spacing = egui::vec2(8.0, 6.0);
        s.spacing.button_padding = egui::vec2(9.0, 4.0);
        s.spacing.slider_width = 112.0;
        s.visuals.selection.bg_fill = DESTAQUE;
        s.visuals.selection.stroke.color = Color32::WHITE;
        s.visuals.panel_fill = Color32::from_rgb(246, 245, 242);
    });
}

/// Etapa do painel; clicar no título recolhe ou abre.
fn etapa(ui: &mut egui::Ui, nome: &str, f: impl FnOnce(&mut egui::Ui)) {
    ui.add_space(6.0);
    egui::CollapsingHeader::new(RichText::new(nome).strong().size(15.0)).default_open(true).show_unindented(ui, f);
}

/// Botão largo da ação principal de uma etapa.
fn principal(ui: &mut egui::Ui, pode: bool, s: &str) -> bool {
    let b = Button::new(RichText::new(s).color(Color32::WHITE).strong()).fill(DESTAQUE).min_size(egui::vec2(ui.available_width(), 30.0));
    ui.add_enabled(pode, b).clicked()
}
