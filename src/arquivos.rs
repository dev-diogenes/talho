//! Leitura de STL, OBJ e 3MF e gravação de STL e 3MF.

use crate::malha::{cor_automatica, pontas, Cor, Malha, Modelo, NADA};
use glam::{Mat4, Vec3};
use quick_xml::events::{BytesStart, Event};
use rustc_hash::FxHashMap;
use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::Path;

pub type Res<T> = Result<T, String>;

fn erro<E: std::fmt::Display>(o_que: &str) -> impl Fn(E) -> String + '_ {
    move |e| format!("{o_que}: {e}")
}

pub fn abrir(caminho: &Path) -> Res<Modelo> {
    let ext = caminho.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
    let m = match ext.as_str() {
        "stl" => abrir_stl(&std::fs::read(caminho).map_err(erro("Não consegui ler o arquivo"))?)?,
        "obj" => abrir_obj(caminho)?,
        "3mf" => abrir_3mf(caminho)?,
        _ => return Err("Formato não aceito. Use STL, OBJ ou 3MF.".into()),
    };
    if m.malha.t.is_empty() {
        return Err("O arquivo não tem nenhum triângulo.".into());
    }
    if m.malha.v.iter().any(|p| !p.is_finite()) {
        return Err("O arquivo tem coordenadas inválidas.".into());
    }
    Ok(m)
}

fn tres(s: &str) -> Option<Vec3> {
    let mut i = s.split_ascii_whitespace().map(|x| x.parse::<f32>());
    Some(Vec3::new(i.next()?.ok()?, i.next()?.ok()?, i.next()?.ok()?))
}

// ---------------------------------------------------------------- STL

fn abrir_stl(b: &[u8]) -> Res<Modelo> {
    let mut m = Malha::default();
    let n = if b.len() >= 84 { u32::from_le_bytes(b[80..84].try_into().unwrap()) as usize } else { 0 };
    let cabe = b.len() >= 84 && n > 0 && (b.len() - 84) / 50 >= n;
    // Alguns STL binários também começam com "solid"; nesse caso vale o tamanho exato.
    let binario = cabe && (!b.starts_with(b"solid") || b.len() == 84 + n * 50);
    if binario {
        m.v.reserve(n * 3);
        for f in b[84..84 + n * 50].chunks_exact(50) {
            for k in 0..3 {
                let x = |j: usize| {
                    let i = 12 + k * 12 + j * 4;
                    f32::from_le_bytes(f[i..i + 4].try_into().unwrap())
                };
                m.v.push(Vec3::new(x(0), x(1), x(2)));
            }
        }
    } else {
        for l in String::from_utf8_lossy(b).lines() {
            if let Some(r) = l.trim_start().strip_prefix("vertex") {
                m.v.push(tres(r).ok_or("STL de texto com um vértice ilegível.")?);
            }
        }
    }
    m.t = (0..m.v.len() as u32 / 3).map(|i| [i * 3, i * 3 + 1, i * 3 + 2]).collect();
    m.soldar();
    Ok(Modelo::novo(m))
}

pub fn salvar_stl(m: &Malha, caminho: &Path) -> Res<()> {
    let f = File::create(caminho).map_err(erro("Não consegui criar o STL"))?;
    let mut w = BufWriter::with_capacity(1 << 20, f);
    let mut grava = || -> std::io::Result<()> {
        w.write_all(&[b' '; 80])?;
        w.write_all(&(m.t.len() as u32).to_le_bytes())?;
        for i in 0..m.t.len() {
            let [a, b, c] = m.tri(i);
            for p in [m.normal2(i).normalize_or_zero(), a, b, c] {
                for x in p.to_array() {
                    w.write_all(&x.to_le_bytes())?;
                }
            }
            w.write_all(&[0, 0])?;
        }
        w.flush()
    };
    grava().map_err(erro("Não consegui gravar o STL"))
}

// ---------------------------------------------------------------- OBJ

fn rgb8(c: Vec3) -> [u8; 3] {
    c.to_array().map(|c| (c.clamp(0.0, 1.0) * 255.0).round() as u8)
}

fn abrir_obj(caminho: &Path) -> Res<Modelo> {
    let bytes = std::fs::read(caminho).map_err(erro("Não consegui ler o OBJ"))?;
    let s = String::from_utf8_lossy(&bytes);
    let mut m = Malha::default();
    let mut rot = Vec::new();
    let mut paleta = Paleta::default();
    let mut kd: FxHashMap<String, [u8; 3]> = FxHashMap::default();
    let mut cores_v: Vec<Option<[u8; 3]>> = Vec::new();
    let mut atual: Option<u16> = None;
    for l in s.lines() {
        let l = l.trim();
        if let Some(r) = l.strip_prefix("v ") {
            m.v.push(tres(r).ok_or("OBJ com um vértice ilegível.")?);
            let mut resto = r.split_ascii_whitespace().skip(3);
            let c = (resto.next(), resto.next(), resto.next());
            cores_v.push(match c {
                (Some(a), Some(b), Some(c)) => tres(&format!("{a} {b} {c}")).map(rgb8),
                _ => None,
            });
        } else if let Some(r) = l.strip_prefix("f ") {
            let n = m.v.len() as i64;
            let f: Vec<u32> = r
                .split_ascii_whitespace()
                .filter_map(|p| p.split('/').next()?.parse::<i64>().ok())
                .map(|i| if i < 0 { n + i } else { i - 1 })
                .filter(|&i| i >= 0 && i < n)
                .map(|i| i as u32)
                .collect();
            for k in 1..f.len().saturating_sub(1) {
                m.t.push([f[0], f[k], f[k + 1]]);
                rot.push(match (atual, cores_v[f[0] as usize]) {
                    (Some(r), _) => r,
                    (None, Some(c)) => paleta.rgb(c),
                    _ => paleta.rgb(cor_automatica(0)),
                });
            }
        } else if let Some(r) = l.strip_prefix("mtllib ") {
            let Ok(b) = std::fs::read(caminho.with_file_name(r.trim())) else { continue };
            let mut nome = String::new();
            for l in String::from_utf8_lossy(&b).lines() {
                let l = l.trim();
                if let Some(n) = l.strip_prefix("newmtl ") {
                    nome = n.trim().into();
                } else if let Some(c) = l.strip_prefix("Kd ").and_then(tres) {
                    kd.insert(nome.clone(), rgb8(c));
                }
            }
        } else if let Some(r) = l.strip_prefix("usemtl ") {
            let nome = r.trim();
            let c = kd.get(nome).copied().unwrap_or_else(|| cor_automatica(paleta.cores.len()));
            atual = Some(paleta.pegar(Chave::Nome(nome.into()), nome, c));
        }
    }
    let ficaram = m.soldar();
    let rotulo = ficaram.iter().map(|&i| rot[i as usize]).collect();
    Ok(Modelo { malha: m, rotulo, paleta: paleta.cores })
}

// ---------------------------------------------------------------- Paleta

#[derive(Clone, PartialEq, Eq, Hash)]
enum Chave {
    Rgb([u8; 3]),
    Filamento(u32),
    Nome(String),
}

#[derive(Default)]
struct Paleta {
    cores: Vec<Cor>,
    chaves: FxHashMap<Chave, u16>,
}

impl Paleta {
    fn pegar(&mut self, k: Chave, nome: &str, rgb: [u8; 3]) -> u16 {
        if let Some(&i) = self.chaves.get(&k) {
            return i;
        }
        // Acima do limite, o excesso cai na última cor em vez de falhar.
        if self.cores.len() >= u16::MAX as usize - 1 {
            return self.cores.len() as u16 - 1;
        }
        let i = self.cores.len() as u16;
        self.cores.push(Cor { nome: nome.into(), rgb });
        self.chaves.insert(k, i);
        i
    }

    fn rgb(&mut self, c: [u8; 3]) -> u16 {
        let nome = format!("#{:02X}{:02X}{:02X}", c[0], c[1], c[2]);
        self.pegar(Chave::Rgb(c), &nome, c)
    }
}

fn hex(s: &str) -> Option<[u8; 3]> {
    let s = s.trim().trim_start_matches('#');
    let p = |i: usize| u8::from_str_radix(s.get(i..i + 2)?, 16).ok();
    Some([p(0)?, p(2)?, p(4)?])
}

// ---------------------------------------------------------------- 3MF

/// Cor de um triângulo como está no arquivo, antes de saber o filamento do objeto.
#[derive(Clone, Copy, PartialEq, Debug)]
enum CorTri {
    DoObjeto,
    Filamento(u32),
    Material(u32, u32),
}

#[derive(Default)]
struct Objeto {
    malha: Malha,
    cor: Vec<CorTri>,
    partes: Vec<(String, u32, Mat4)>,
    material: Option<(u32, u32)>,
}

impl Objeto {
    fn por(&mut self, t: [u32; 3], c: CorTri) {
        self.malha.t.push(t);
        self.cor.push(c);
    }
}

#[derive(Default)]
struct Arq3mf {
    objetos: FxHashMap<(String, u32), Objeto>,
    materiais: FxHashMap<(String, u32), Vec<[u8; 3]>>,
    itens: Vec<(String, u32, Mat4)>,
}

/// Atributo pelo nome, ignorando o prefixo (`p:path` e `path` são o mesmo).
fn atr(e: &BytesStart, nome: &str) -> Option<String> {
    e.attributes()
        .with_checks(false)
        .flatten()
        .find(|a| a.key.0.rsplit(':').next() == Some(nome))
        .map(|a| a.value.into_owned())
}

fn matriz(s: Option<String>, escala: f32) -> Mat4 {
    let x: Vec<f32> = s.as_deref().unwrap_or("").split_ascii_whitespace().filter_map(|x| x.parse().ok()).collect();
    if x.len() != 12 {
        return Mat4::IDENTITY;
    }
    // O 3MF usa vetor-linha; as linhas do arquivo são as colunas da nossa matriz.
    let c = |i: usize| Vec3::new(x[i], x[i + 1], x[i + 2]);
    Mat4::from_cols(c(0).extend(0.0), c(3).extend(0.0), c(6).extend(0.0), (c(9) * escala).extend(1.0))
}

fn ler_model(r: impl Read, arq: &str, d: &mut Arq3mf) -> Res<()> {
    let mut x = quick_xml::Reader::from_reader(BufReader::with_capacity(1 << 18, r));
    let mut buf = Vec::new();
    let mut escala = 1.0f32;
    let (mut id, mut grupo) = (0u32, 0u32);
    let mut ob = Objeto::default();
    loop {
        buf.clear();
        let ev = x.read_event_into(&mut buf).map_err(erro("3MF com XML inválido"))?;
        let e = match &ev {
            Event::Eof => return Ok(()),
            Event::End(e) => {
                if e.local_name().into_inner() == "object" {
                    for v in &mut ob.malha.v {
                        *v *= escala;
                    }
                    d.objetos.insert((arq.into(), id), std::mem::take(&mut ob));
                }
                continue;
            }
            Event::Start(e) | Event::Empty(e) => e,
            _ => continue,
        };
        let n = |a: &str| atr(e, a).and_then(|s| s.parse::<u32>().ok());
        let destino = || {
            let p = atr(e, "path").map(|p| p.trim_start_matches('/').to_string()).unwrap_or_else(|| arq.into());
            (p, n("objectid").unwrap_or(0), matriz(atr(e, "transform"), escala))
        };
        match e.local_name().into_inner() {
            "vertex" => {
                let mut p = Vec3::ZERO;
                for a in e.attributes().with_checks(false).flatten() {
                    let v = || a.value.trim().parse::<f32>().map_err(erro("Vértice ilegível no 3MF"));
                    match a.key.0 {
                        "x" => p.x = v()?,
                        "y" => p.y = v()?,
                        "z" => p.z = v()?,
                        _ => {}
                    }
                }
                ob.malha.v.push(p);
            }
            "triangle" => {
                let mut t = [0u32; 3];
                let (mut pid, mut p1) = (None, None);
                let mut pintura = None;
                for a in e.attributes().with_checks(false).flatten() {
                    let num = || a.value.trim().parse::<u32>().map_err(erro("Triângulo ilegível no 3MF"));
                    match a.key.0 {
                        "v1" => t[0] = num()?,
                        "v2" => t[1] = num()?,
                        "v3" => t[2] = num()?,
                        "pid" => pid = Some(num()?),
                        "p1" => p1 = Some(num()?),
                        "paint_color" | "slic3rpe:mmu_segmentation" => pintura = Some(a.value.into_owned()),
                        _ => {}
                    }
                }
                if t.iter().any(|&k| k as usize >= ob.malha.v.len()) {
                    return Err("3MF com um triângulo que aponta para um vértice inexistente.".into());
                }
                let grupo_ob = ob.material.map(|m| m.0);
                match (pintura.filter(|p| !p.is_empty()), pid, p1) {
                    (Some(p), _, _) => pintar_subdividido(&mut ob, t, &p),
                    (None, Some(g), p) => ob.por(t, CorTri::Material(g, p.unwrap_or(0))),
                    (None, None, Some(p)) if grupo_ob.is_some() => ob.por(t, CorTri::Material(grupo_ob.unwrap(), p)),
                    _ => ob.por(t, CorTri::DoObjeto),
                }
            }
            "object" => {
                id = n("id").unwrap_or(0);
                ob = Objeto { material: n("pid").map(|g| (g, n("pindex").unwrap_or(0))), ..Default::default() };
            }
            "component" => ob.partes.push(destino()),
            "item" => d.itens.push(destino()),
            "basematerials" | "colorgroup" => {
                grupo = n("id").unwrap_or(0);
                d.materiais.insert((arq.into(), grupo), vec![]);
            }
            "base" | "color" => {
                let c = atr(e, "displaycolor").or_else(|| atr(e, "color")).and_then(|s| hex(&s)).unwrap_or([200; 3]);
                if let Some(g) = d.materiais.get_mut(&(arq.to_string(), grupo)) {
                    g.push(c);
                }
            }
            "model" => {
                escala = match atr(e, "unit").as_deref() {
                    Some("micron") => 0.001,
                    Some("centimeter") => 10.0,
                    Some("inch") => 25.4,
                    Some("foot") => 304.8,
                    Some("meter") => 1000.0,
                    _ => 1.0,
                }
            }
            _ => {}
        }
    }
}

/// Pintura de fatiador: cada dígito hexadecimal, lido de trás para a frente, é um nó
/// de uma árvore que divide o triângulo. Os 2 bits baixos dizem quantos lados foram
/// divididos (0 = folha); os 2 altos, a cor da folha ou o lado especial da divisão.
fn pintar_subdividido(ob: &mut Objeto, t: [u32; 3], s: &str) {
    let mut d = s.bytes().rev().filter_map(|c| (c as char).to_digit(16));
    let antes = ob.malha.t.len();
    if folhas(ob, t, &mut d, 0).is_none() {
        // Código que não dá para entender: mantém o triângulo inteiro, sem pintura.
        ob.malha.t.truncate(antes);
        ob.cor.truncate(antes);
        ob.por(t, CorTri::DoObjeto);
    }
}

fn folhas(ob: &mut Objeto, t: [u32; 3], d: &mut impl Iterator<Item = u32>, nivel: u32) -> Option<()> {
    let c = d.next()?;
    let (lados, alto) = (c & 3, c >> 2);
    if lados == 0 {
        let mut estado = alto;
        if alto == 3 {
            let mut x = d.next()?;
            while x == 15 {
                estado += 15;
                x = d.next()?;
            }
            estado += x;
        }
        ob.por(t, if estado == 0 { CorTri::DoObjeto } else { CorTri::Filamento(estado) });
        return Some(());
    }
    if nivel > 24 {
        return None;
    }
    let mut v = t;
    v.rotate_left(alto as usize % 3);
    let [a, b, c] = v;
    let mut meio = |p: u32, q: u32| {
        // Vértice novo a cada vez; o soldar() junta os que caem no mesmo lugar.
        let m = (ob.malha.v[p as usize] + ob.malha.v[q as usize]) * 0.5;
        ob.malha.v.push(m);
        ob.malha.v.len() as u32 - 1
    };
    let filhos: Vec<[u32; 3]> = match lados {
        1 => {
            let m = meio(b, c);
            vec![[a, b, m], [m, c, a]]
        }
        2 => {
            let (m, n) = (meio(a, b), meio(a, c));
            vec![[a, m, n], [m, b, n], [b, c, n]]
        }
        _ => {
            let (m, n, o) = (meio(a, b), meio(b, c), meio(c, a));
            vec![[a, m, o], [m, b, n], [n, c, o], [m, n, o]]
        }
    };
    for f in filhos.into_iter().rev() {
        folhas(ob, f, d, nivel + 1)?;
    }
    Some(())
}

/// Depois da pintura subdividida, um triângulo pode ter o vizinho dividido no meio da
/// aresta comum. Aqui ele é dividido também, para a malha continuar fechada.
fn fechar_emendas(m: &mut Malha, cor: &mut Vec<CorTri>) {
    let viz = m.vizinhanca();
    let mut pos: FxHashMap<[u32; 3], u32> = FxHashMap::default();
    for h in (0..viz.len() as u32).filter(|&h| viz[h as usize] == NADA) {
        let (a, b) = pontas(&m.t, h);
        for k in [a, b] {
            pos.insert(m.v[k as usize].to_array().map(f32::to_bits), k);
        }
    }
    if pos.is_empty() {
        return;
    }
    let meio = |a: u32, b: u32| {
        let p = (m.v[a as usize] + m.v[b as usize]) * 0.5 + Vec3::ZERO;
        pos.get(&p.to_array().map(f32::to_bits)).copied()
    };
    let (mut t2, mut c2) = (Vec::with_capacity(m.t.len()), Vec::with_capacity(m.t.len()));
    let mut pilha = Vec::new();
    for (i, &t) in m.t.iter().enumerate() {
        pilha.push((t, 0));
        while let Some((t, n)) = pilha.pop() {
            let achou = (0..3).find_map(|k| meio(t[k], t[(k + 1) % 3]).map(|p| (k, p)));
            match achou {
                Some((k, p)) if n < 40 && !t.contains(&p) => {
                    let (a, b, c) = (t[k], t[(k + 1) % 3], t[(k + 2) % 3]);
                    pilha.push(([a, p, c], n + 1));
                    pilha.push(([p, b, c], n + 1));
                }
                _ => {
                    t2.push(t);
                    c2.push(cor[i]);
                }
            }
        }
    }
    m.t = t2;
    *cor = c2;
}

fn abrir_3mf(caminho: &Path) -> Res<Modelo> {
    let f = File::open(caminho).map_err(erro("Não consegui abrir o 3MF"))?;
    let mut z = zip::ZipArchive::new(BufReader::new(f)).map_err(erro("O 3MF está corrompido"))?;
    let nomes: Vec<String> = (0..z.len()).filter_map(|i| z.by_index(i).ok()?.name().ok().map(|n| n.into_owned())).collect();
    let mut d = Arq3mf::default();
    for n in nomes.iter().filter(|n| n.to_lowercase().ends_with(".model")) {
        let f = z.by_name(n).map_err(erro("O 3MF está corrompido"))?;
        ler_model(f, n.trim_start_matches('/'), &mut d)?;
    }
    let mut texto = |alvo: &str| -> String {
        let mut s = Vec::new();
        if let Ok(mut f) = z.by_name(alvo) {
            let _ = f.read_to_end(&mut s);
        }
        String::from_utf8_lossy(&s).into_owned()
    };
    let fil = cores_filamento(&texto("Metadata/project_settings.config"), &texto("Metadata/Slic3r_PE.config"));
    let extr = extrusores(&texto("Metadata/model_settings.config"));

    // Só os objetos que estão na mesa; sem mesa, todos os que têm malha.
    if d.itens.is_empty() {
        d.itens = d.objetos.iter().filter(|(_, o)| !o.malha.t.is_empty()).map(|((p, i), _)| (p.clone(), *i, Mat4::IDENTITY)).collect();
        d.itens.sort_by(|a, b| (&a.0, a.1).cmp(&(&b.0, b.1)));
    }
    for o in d.objetos.values_mut().filter(|o| !o.malha.t.is_empty()) {
        let ficaram = o.malha.soldar();
        o.cor = ficaram.iter().map(|&i| o.cor[i as usize]).collect();
        fechar_emendas(&mut o.malha, &mut o.cor);
    }
    let mut j = Juntador { d: &d, extr: &extr, fil: &fil, saida: Modelo::default(), pal: Paleta::default() };
    for (p, i, m) in &d.itens {
        j.juntar(p, *i, *m, *i, None, 0);
    }
    let mut saida = j.saida;
    saida.paleta = j.pal.cores;
    Ok(saida)
}

type Extrusores = FxHashMap<(u32, Option<u32>), u32>;

struct Juntador<'a> {
    d: &'a Arq3mf,
    extr: &'a Extrusores,
    fil: &'a [[u8; 3]],
    saida: Modelo,
    pal: Paleta,
}

impl Juntador<'_> {
    fn juntar(&mut self, arq: &str, id: u32, m: Mat4, raiz: u32, ext: Option<u32>, nivel: u32) {
        let Some(o) = self.d.objetos.get(&(arq.to_string(), id)) else { return };
        if nivel > 16 {
            return;
        }
        let ext = self.extr.get(&(raiz, Some(id))).or_else(|| self.extr.get(&(raiz, None))).copied().or(ext);
        let base = self.saida.malha.v.len() as u32;
        self.saida.malha.v.extend(o.malha.v.iter().map(|&p| m.transform_point3(p)));
        let espelha = m.determinant() < 0.0;
        let mut ultimo: Option<(CorTri, u16)> = None;
        for (t, &c) in o.malha.t.iter().zip(&o.cor) {
            let t = t.map(|k| k + base);
            self.saida.malha.t.push(if espelha { [t[0], t[2], t[1]] } else { t });
            let r = match ultimo {
                Some((c0, r)) if c0 == c => r,
                _ => match (c, o.material, ext) {
                    (CorTri::Material(g, p), _, _) => self.material(arq, g, p),
                    (CorTri::DoObjeto, Some((g, p)), None) => self.material(arq, g, p),
                    (CorTri::Filamento(n), _, _) => self.filamento(n),
                    (CorTri::DoObjeto, _, e) => self.filamento(e.unwrap_or(1)),
                },
            };
            ultimo = Some((c, r));
            self.saida.rotulo.push(r);
        }
        for (p, i, k) in &o.partes {
            self.juntar(p, *i, m * *k, raiz, ext, nivel + 1);
        }
    }

    fn material(&mut self, arq: &str, g: u32, p: u32) -> u16 {
        let rgb = self.d.materiais.get(&(arq.to_string(), g)).and_then(|x| x.get(p as usize)).copied();
        self.pal.rgb(rgb.unwrap_or(cor_automatica(p as usize)))
    }

    fn filamento(&mut self, n: u32) -> u16 {
        let i = n.max(1) as usize - 1;
        let c = self.fil.get(i).copied().unwrap_or(cor_automatica(i));
        self.pal.pegar(Chave::Filamento(n), &format!("Filamento {n}"), c)
    }
}

fn cores_filamento(bambu: &str, prusa: &str) -> Vec<[u8; 3]> {
    if let Some(i) = bambu.find("\"filament_colour\"") {
        let r = &bambu[i..];
        if let (Some(a), Some(b)) = (r.find('['), r.find(']')) {
            if a < b {
                return r[a + 1..b].split(',').map(|x| hex(x.trim().trim_matches('"')).unwrap_or([200; 3])).collect();
            }
        }
    }
    for l in prusa.lines() {
        let l = l.trim_start_matches(';').trim();
        if let Some(r) = l.strip_prefix("extruder_colour").or_else(|| l.strip_prefix("filament_colour")) {
            let c: Vec<_> = r.trim_start_matches([' ', '=']).split(';').filter_map(hex).collect();
            if !c.is_empty() {
                return c;
            }
        }
    }
    vec![]
}

/// Filamento de cada objeto (chave sem parte) e de cada parte dele.
fn extrusores(xml: &str) -> Extrusores {
    let mut r = Extrusores::default();
    let mut x = quick_xml::Reader::from_reader(xml.as_bytes());
    let (mut ob, mut parte) = (0, None);
    let mut buf = Vec::new();
    loop {
        buf.clear();
        match x.read_event_into(&mut buf) {
            Ok(Event::Start(e)) | Ok(Event::Empty(e)) => {
                let num = |a: &str| atr(&e, a).and_then(|s| s.parse::<u32>().ok());
                match e.local_name().into_inner() {
                    "object" => (ob, parte) = (num("id").unwrap_or(0), None),
                    "part" => parte = num("id"),
                    "metadata" if atr(&e, "key").as_deref() == Some("extruder") => {
                        if let Some(v) = num("value").filter(|&v| v > 0) {
                            r.insert((ob, parte), v);
                        }
                    }
                    _ => {}
                }
            }
            Ok(Event::End(e)) if e.local_name().into_inner() == "part" => parte = None,
            Ok(Event::Eof) | Err(_) => return r,
            _ => {}
        }
    }
}

// ---------------------------------------------------------------- Gravar 3MF

/// Um corpo a gravar: nome, malha e cor (uma só, ou uma por triângulo).
pub struct Corpo<'a> {
    pub nome: &'a str,
    pub malha: &'a Malha,
    pub cores: CoresCorpo<'a>,
}

pub enum CoresCorpo<'a> {
    Uma(usize),
    PorTriangulo(&'a [u16]),
}

fn escapar(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

const TIPOS: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="model" ContentType="application/vnd.ms-package.3dmanufacturing-3dmodel+xml"/></Types>"#;

const RELACOES: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Target="/3D/3dmodel.model" Id="rel0" Type="http://schemas.microsoft.com/3dmanufacturing/2013/01/3dmodel"/></Relationships>"#;

const CABECA: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<model unit="millimeter" xml:lang="pt-BR" xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02">
<metadata name="Application">Talho</metadata>
<resources>
<basematerials id="1">"#;

pub fn salvar_3mf(corpos: &[Corpo], paleta: &[Cor], caminho: &Path) -> Res<()> {
    gravar_3mf(corpos, paleta, caminho).map_err(erro("Não consegui gravar o 3MF"))
}

fn gravar_3mf(corpos: &[Corpo], paleta: &[Cor], caminho: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let mut z = zip::ZipWriter::new(BufWriter::new(File::create(caminho)?));
    let op = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated)
        .large_file(true);
    z.start_file("[Content_Types].xml", op)?;
    z.write_all(TIPOS.as_bytes())?;
    z.start_file("_rels/.rels", op)?;
    z.write_all(RELACOES.as_bytes())?;
    z.start_file("3D/3dmodel.model", op)?;
    {
        let mut w = BufWriter::with_capacity(1 << 20, &mut z);
        writeln!(w, "{CABECA}")?;
        for c in paleta {
            let [r, g, b] = c.rgb;
            writeln!(w, "<base name=\"{}\" displaycolor=\"#{r:02X}{g:02X}{b:02X}\"/>", escapar(&c.nome))?;
        }
        writeln!(w, "</basematerials>")?;
        for (i, c) in corpos.iter().enumerate() {
            let p = if let CoresCorpo::Uma(p) = c.cores { p } else { 0 };
            writeln!(w, "<object id=\"{}\" type=\"model\" name=\"{}\" pid=\"1\" pindex=\"{p}\"><mesh><vertices>", i + 2, escapar(c.nome))?;
            for v in &c.malha.v {
                writeln!(w, "<vertex x=\"{}\" y=\"{}\" z=\"{}\"/>", v.x, v.y, v.z)?;
            }
            writeln!(w, "</vertices><triangles>")?;
            for (k, t) in c.malha.t.iter().enumerate() {
                write!(w, "<triangle v1=\"{}\" v2=\"{}\" v3=\"{}\"", t[0], t[1], t[2])?;
                if let CoresCorpo::PorTriangulo(r) = c.cores {
                    write!(w, " pid=\"1\" p1=\"{}\"", r[k])?;
                }
                writeln!(w, "/>")?;
            }
            writeln!(w, "</triangles></mesh></object>")?;
        }
        writeln!(w, "</resources>\n<build>")?;
        for i in 0..corpos.len() {
            writeln!(w, "<item objectid=\"{}\"/>", i + 2)?;
        }
        writeln!(w, "</build>\n</model>")?;
        w.flush()?;
    }
    z.finish()?.flush()?;
    Ok(())
}

#[cfg(test)]
pub mod testes {
    use super::*;

    pub fn cubo() -> Malha {
        let v = (0..8).map(|i| Vec3::new((i & 1) as f32, (i >> 1 & 1) as f32, (i >> 2) as f32) * 10.0).collect();
        let t = vec![
            [0, 2, 1], [1, 2, 3], [4, 5, 6], [5, 7, 6], [0, 1, 4], [1, 5, 4],
            [2, 6, 3], [3, 6, 7], [0, 4, 2], [2, 4, 6], [1, 3, 5], [3, 7, 5],
        ];
        Malha { v, t }
    }

    #[test]
    fn cubo_fechado() {
        let c = cubo();
        assert_eq!(c.arestas_abertas(), 0);
        assert!((c.volume() - 1000.0).abs() < 1e-3);
    }

    #[test]
    fn pintura_dividida_continua_fechada() {
        // Códigos: triângulo inteiro, filamento alto (estendido) e divisões em 1, 2 e 3 lados,
        // com uma divisão dentro de outra.
        for codigo in ["4", "8", "0C", "1C", "48403", "848484033", "481", "4845", "48842"] {
            let mut o = Objeto { malha: cubo(), ..Default::default() };
            let t = std::mem::take(&mut o.malha.t);
            for (i, t) in t.into_iter().enumerate() {
                if i == 4 {
                    pintar_subdividido(&mut o, t, codigo);
                } else {
                    o.por(t, CorTri::DoObjeto);
                }
            }
            let f = o.malha.soldar();
            o.cor = f.iter().map(|&i| o.cor[i as usize]).collect();
            fechar_emendas(&mut o.malha, &mut o.cor);
            assert_eq!(o.malha.arestas_abertas(), 0, "código {codigo}");
            assert!((o.malha.volume() - 1000.0).abs() < 1e-2);
            assert!(o.cor.iter().any(|c| *c != CorTri::DoObjeto), "código {codigo}");
        }
    }

    #[test]
    fn salva_e_abre_3mf_colorido() {
        let m = Modelo {
            malha: cubo(),
            rotulo: vec![0, 0, 1, 1, 0, 0, 0, 0, 0, 0, 0, 0],
            paleta: vec![Cor { nome: "A & B".into(), rgb: [1, 2, 3] }, Cor { nome: "C".into(), rgb: [200, 100, 50] }],
        };
        let p = std::env::temp_dir().join("talho-teste.3mf");
        salvar_3mf(&[Corpo { nome: "x", malha: &m.malha, cores: CoresCorpo::PorTriangulo(&m.rotulo) }], &m.paleta, &p).unwrap();
        let n = abrir(&p).unwrap();
        std::fs::remove_file(&p).unwrap();
        assert_eq!(n.malha.t.len(), 12);
        assert_eq!(n.rotulo, m.rotulo);
        assert_eq!(n.paleta[1].rgb, [200, 100, 50]);
    }
}
