//! Pinos e furos nas superfícies de corte. Nada de operação booleana: abre um círculo na
//! tampa de cada peça e puxa a parede dali, para fora numa e para dentro na outra.

use crate::bvh::Bvh;
use crate::corte::{Metodo, Peca, ENCAIXE, PELE, PINO};
use crate::malha::Malha;
use crate::tampa::triangular;
use glam::{DVec2, DVec3, Vec3};
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Tipo {
    /// O pino sai de uma peça e entra na outra.
    Preso,
    /// Furo nas duas e um pino avulso para imprimir à parte.
    Solto,
}

#[derive(Clone, Copy, Debug)]
pub struct Opcoes {
    pub tipo: Tipo,
    /// Diâmetro em mm; zero escolhe pelo tamanho da junta.
    pub diametro: f32,
    /// Quanto o furo é maior que o pino, no diâmetro, em mm.
    pub folga: f32,
    /// Pinos por junta, no máximo.
    pub por_junta: usize,
    /// Pino único com um lado reto, para a peça não girar.
    pub travar: bool,
}

impl Default for Opcoes {
    fn default() -> Self {
        Opcoes { tipo: Tipo::Preso, diametro: 0.0, folga: 0.3, por_junta: 2, travar: true }
    }
}

#[derive(Default, Debug, PartialEq)]
pub struct Resumo {
    pub pinos: usize,
    pub juntas: usize,
    /// Juntas onde não coube pino.
    pub sem_espaco: usize,
}

/// Diâmetro mínimo que ainda imprime firme.
const MENOR: f32 = 2.0;
/// Parede mínima em volta do furo.
const PAREDE: f32 = 0.8;
/// Sobra no fundo do furo.
const FUNDO: f32 = 0.5;
/// Lados do círculo.
const LADOS: usize = 48;

/// Onde duas peças se encostam: centros dos triângulos comuns e a distância até o contorno.
struct Junta {
    a: usize,
    b: usize,
    corte: u32,
    /// (posição, distância ao contorno da junta)
    pontos: Vec<(Vec3, f32)>,
}

/// Pino aprovado, antes de mexer nas malhas.
#[derive(Clone, Copy)]
struct Lugar {
    p: Vec3,
    /// Da peça do pino para a peça do furo.
    n: Vec3,
    macho: usize,
    femea: usize,
    corte: u32,
    raio: f32,
    /// Quanto entra na fêmea e, com pino avulso, no macho.
    fundo: f32,
    fundo_macho: f32,
    reto: bool,
}

struct Oficina<'a> {
    pecas: &'a [Peca],
    bvh: Vec<Option<Bvh>>,
    op: Opcoes,
    /// Furos e pinos já aprovados: peça, ponta, outra ponta, raio.
    ocupado: Vec<(usize, Vec3, Vec3, f32)>,
}

/// Cria pinos em todas as juntas entre as peças `usar`.
pub fn automaticos(pecas: &mut Vec<Peca>, usar: &[bool], op: &Opcoes) -> Resumo {
    let juntas = juntas(pecas, usar);
    let mut r = Resumo { juntas: juntas.len(), ..Default::default() };
    let mut lugares = vec![];
    {
        let mut of = Oficina::nova(pecas, juntas.iter().flat_map(|j| [j.a, j.b]), op);
        for j in &juntas {
            let l = of.planejar(j);
            if l.is_empty() {
                r.sem_espaco += 1;
            }
            lugares.extend(l);
        }
    }
    r.pinos = lugares.into_iter().filter(|l| aplicar(pecas, l, op)).count();
    r
}

/// Põe um pino onde a pessoa clicou: triângulo `tri` da peça `i`, no ponto `p`.
pub fn em(pecas: &mut Vec<Peca>, usar: &[bool], i: usize, tri: u32, p: Vec3, op: &Opcoes) -> Result<(), String> {
    let corte = pecas[i].classe[tri as usize];
    if corte == PELE || corte >= ENCAIXE {
        return Err("Clique numa face de corte, onde a peça encosta na outra.".into());
    }
    let js: Vec<Junta> = juntas_de(pecas, usar, &[corte]);
    let perto = |j: &Junta| j.pontos.iter().map(|x| x.0.distance_squared(p)).fold(f32::INFINITY, f32::min);
    let j = js
        .iter()
        .filter(|j| j.a == i || j.b == i)
        .min_by(|a, b| perto(a).total_cmp(&perto(b)))
        .ok_or("Não achei a peça vizinha desta face entre as peças marcadas.")?;
    let d = j.pontos.iter().min_by(|a, b| a.0.distance_squared(p).total_cmp(&b.0.distance_squared(p))).unwrap().1;
    let maior = j.pontos.iter().map(|x| x.1).fold(0.0, f32::max);
    let lugar = {
        let of = Oficina::nova(pecas, [j.a, j.b].into_iter(), op);
        // Se o tamanho ideal não couber ali, tenta menores.
        let r0 = of.raio(maior);
        [1.0, 0.85, 0.7]
            .iter()
            .map(|k| (r0 * k).max(if op.diametro > 0.0 { r0 } else { MENOR * 0.5 }))
            .find_map(|r| if d < r + op.folga * 0.5 + 0.3 { None } else { of.testar(j, p, r, op.travar) })
    };
    let l = lugar.ok_or("Não cabe um pino aqui: perto demais da borda ou a peça é fina. Tente outro ponto ou um diâmetro menor.")?;
    if aplicar(pecas, &l, op) {
        Ok(())
    } else {
        Err("A superfície é dobrada demais neste ponto. Tente outro.".into())
    }
}

fn juntas(pecas: &[Peca], usar: &[bool]) -> Vec<Junta> {
    let mut cortes: Vec<u32> = pecas
        .par_iter()
        .zip(usar)
        .filter(|x| *x.1)
        .flat_map_iter(|(p, _)| p.classe.iter().copied().filter(|&c| c != PELE && c < ENCAIXE).collect::<FxHashSet<u32>>())
        .collect();
    cortes.sort_unstable();
    cortes.dedup();
    juntas_de(pecas, usar, &cortes)
}

fn juntas_de(pecas: &[Peca], usar: &[bool], cortes: &[u32]) -> Vec<Junta> {
    // Triângulos de cada corte em cada peça.
    let quero: FxHashSet<u32> = cortes.iter().copied().collect();
    let faces: Vec<FxHashMap<u32, Vec<u32>>> = pecas
        .par_iter()
        .zip(usar)
        .map(|(p, &u)| {
            let mut m: FxHashMap<u32, Vec<u32>> = FxHashMap::default();
            if u && !p.pino {
                for (i, c) in p.classe.iter().enumerate() {
                    if quero.contains(c) {
                        m.entry(*c).or_default().push(i as u32);
                    }
                }
            }
            m
        })
        .collect();
    cortes
        .par_iter()
        .flat_map_iter(|&c| {
            let quem: Vec<usize> = (0..pecas.len()).filter(|&i| faces[i].contains_key(&c)).collect();
            let mut s = vec![];
            for (k, &a) in quem.iter().enumerate() {
                for &b in &quem[k + 1..] {
                    // Procura a partir da peça com menos área neste corte.
                    let (a, b) = if faces[a][&c].len() <= faces[b][&c].len() { (a, b) } else { (b, a) };
                    s.extend(encontro(pecas, a, &faces[a][&c], b, &faces[b][&c], c));
                }
            }
            s
        })
        .collect()
}

/// Partes da face `fa` (peça a) que encostam em `fb` (peça b), uma junta por pedaço contínuo.
fn encontro(pecas: &[Peca], a: usize, fa: &[u32], b: usize, fb: &[u32], corte: u32) -> Vec<Junta> {
    let (ma, mb) = (&pecas[a].malha, &pecas[b].malha);
    let sb = Malha { v: mb.v.clone(), t: fb.iter().map(|&t| mb.t[t as usize]).collect() };
    let bv = Bvh::nova(&sb);
    let toca: Vec<[u32; 3]> = fa
        .iter()
        .filter(|&&t| {
            let n = ma.normal2(t as usize).normalize_or_zero();
            bv.perto_em(&sb, ma.centro_tri(t as usize), 0.03, |_| true)
                .is_some_and(|(_, _, k)| sb.normal2(k as usize).normalize_or_zero().dot(n) < -0.5)
        })
        .map(|&t| ma.t[t as usize])
        .collect();
    if toca.is_empty() {
        return vec![];
    }
    let s = Malha { v: ma.v.clone(), t: toca };
    let viz = s.vizinhanca();
    let (reg, k) = crate::corte::regioes(&vec![0; s.t.len()], &viz);
    // Arestas de parede de pino: a junta que já tem pino não ganha outro.
    let furadas: FxHashSet<(u32, u32)> = (0..ma.t.len())
        .filter(|&t| pecas[a].classe[t] == PINO)
        .flat_map(|t| {
            let f = ma.t[t];
            (0..3).map(move |i| (f[(i + 1) % 3], f[i]))
        })
        .collect();
    let mut bordas: Vec<Vec<[Vec3; 2]>> = vec![vec![]; k];
    let mut tem = vec![false; k];
    for (h, &o) in viz.iter().enumerate() {
        if o == crate::malha::NADA {
            let (p, q) = crate::malha::pontas(&s.t, h as u32);
            bordas[reg[h / 3] as usize].push([s.v[p as usize], s.v[q as usize]]);
            tem[reg[h / 3] as usize] |= furadas.contains(&(p, q));
        }
    }
    let mut js: Vec<(f32, Junta)> = (0..k).map(|_| (0.0, Junta { a, b, corte, pontos: vec![] })).collect();
    for (i, &r) in reg.iter().enumerate() {
        js[r as usize].0 += s.area(i);
        js[r as usize].1.pontos.push((s.centro_tri(i), 0.0));
    }
    let mut saida = vec![];
    for (r, (area, mut j)) in js.into_iter().enumerate() {
        // Contato minúsculo não é junta; com pino já feito, não repete.
        if area < 3.0 || tem[r] {
            continue;
        }
        let passo = j.pontos.len().div_ceil(600);
        j.pontos = j.pontos.into_iter().step_by(passo).collect();
        j.pontos.par_iter_mut().for_each(|x| {
            x.1 = bordas[r].iter().map(|s| distancia(x.0, s)).fold(f32::INFINITY, f32::min).sqrt();
        });
        j.pontos.sort_by(|a, b| b.1.total_cmp(&a.1));
        saida.push(j);
    }
    saida
}

/// Quadrado da distância do ponto ao segmento.
fn distancia(p: Vec3, [a, b]: &[Vec3; 2]) -> f32 {
    let d = *b - *a;
    let t = ((p - *a).dot(d) / d.length_squared().max(1e-12)).clamp(0.0, 1.0);
    (*a + d * t).distance_squared(p)
}

impl<'a> Oficina<'a> {
    fn nova(pecas: &'a [Peca], quais: impl Iterator<Item = usize>, op: &Opcoes) -> Self {
        let quais: FxHashSet<usize> = quais.collect();
        let bvh = (0..pecas.len()).into_par_iter().map(|i| quais.contains(&i).then(|| Bvh::nova(&pecas[i].malha))).collect();
        Oficina { pecas, bvh, op: *op, ocupado: vec![] }
    }

    /// Raio para uma junta cujo maior círculo inscrito tem raio `d`.
    fn raio(&self, d: f32) -> f32 {
        if self.op.diametro > 0.0 {
            return self.op.diametro * 0.5;
        }
        (MENOR + 0.12 * (d - 3.0)).clamp(MENOR, 6.0) * 0.5
    }

    fn planejar(&mut self, j: &Junta) -> Vec<Lugar> {
        let maior = j.pontos.first().map_or(0.0, |x| x.1);
        let r = self.raio(maior);
        let margem = r + self.op.folga * 0.5 + (r * 0.4).max(0.6);
        let bons: Vec<Vec3> = j.pontos.iter().filter(|x| x.1 >= margem).map(|x| x.0).collect();
        if bons.is_empty() {
            return vec![];
        }
        let mais_longe = |de: Vec3, v: &[Vec3]| {
            let mut v = v.to_vec();
            v.sort_by(|a, b| b.distance_squared(de).total_cmp(&a.distance_squared(de)));
            v
        };
        let mut saida: Vec<Lugar> = vec![];
        if self.op.por_junta > 1 {
            let primeiro = mais_longe(bons[0], &bons);
            let a = espalhar(&primeiro, r).into_iter().take(10).find_map(|p| self.testar(j, p, r, false));
            if let Some(a) = a {
                let longe: Vec<Vec3> = mais_longe(a.p, &bons).into_iter().filter(|q| q.distance(a.p) >= r * 7.0).collect();
                let b = espalhar(&longe, r).into_iter().take(10).find_map(|p| self.testar(j, p, r, false));
                // Os dois pinos têm de apontar para o mesmo lado, senão a peça não entra.
                if let Some(b) = b.filter(|b| self.alinhar(j, &a, b.p, r).is_some()) {
                    let b = self.alinhar(j, &a, b.p, r).unwrap();
                    saida = vec![a, b];
                }
            }
        }
        if saida.is_empty() {
            let l = espalhar(&bons, r * 0.5).into_iter().take(25).find_map(|p| self.testar(j, p, r, self.op.travar));
            saida.extend(l);
        }
        for l in &saida {
            let rf = l.raio + self.op.folga * 0.5;
            self.ocupado.push((l.femea, l.p, l.p + l.n * (l.fundo + FUNDO), rf));
            self.ocupado.push((l.macho, l.p, l.p - l.n * l.fundo_macho, rf));
        }
        saida
    }

    /// O segundo pino na mesma direção e no mesmo sentido do primeiro.
    fn alinhar(&self, j: &Junta, a: &Lugar, p: Vec3, r: f32) -> Option<Lugar> {
        self.testar_em(j, p, a.n, r, a.macho, a.femea, false)
    }

    /// Cabe um pino aqui? Escolhe de que peça ele sai: o furo vai na que tem mais fundo.
    fn testar(&self, j: &Junta, p: Vec3, r: f32, reto: bool) -> Option<Lugar> {
        let n = self.direcao(j, p, r)?;
        let x = self.testar_em(j, p, n, r, j.a, j.b, reto);
        let y = self.testar_em(j, p, -n, r, j.b, j.a, reto);
        match (x, y) {
            (Some(x), Some(y)) => Some(if y.fundo > x.fundo + 0.01 { y } else { x }),
            (x, y) => x.or(y),
        }
    }

    /// Normal média da tampa em volta do ponto, saindo da peça `a`.
    fn direcao(&self, j: &Junta, p: Vec3, r: f32) -> Option<Vec3> {
        let a = &self.pecas[j.a];
        let n: Vec3 = (0..a.malha.t.len())
            .filter(|&t| a.classe[t] == j.corte)
            .filter(|&t| a.malha.centro_tri(t).distance(p) < r * 2.5)
            .map(|t| a.malha.normal2(t))
            .sum();
        n.try_normalize()
    }

    fn testar_em(&self, j: &Junta, p: Vec3, n: Vec3, r: f32, macho: usize, femea: usize, reto: bool) -> Option<Lugar> {
        let rf = r + self.op.folga * 0.5;
        // O disco precisa ser regular nas duas tampas.
        for (i, n) in [(macho, n), (femea, -n)] {
            retalho(&self.pecas[i], j.corte, p, n, rf * 1.12)?;
        }
        let alvo = r * 3.2;
        let minimo = (r * 1.2).max(1.2);
        let fundo = self.espaco(femea, j.corte, p, n, rf, alvo + FUNDO) - FUNDO;
        if fundo < minimo {
            return None;
        }
        let fundo_macho = match self.op.tipo {
            Tipo::Preso => {
                // O pé do pino precisa de material atrás.
                if self.espaco(macho, j.corte, p, -n, r * 0.8, 1.2) < 0.8 {
                    return None;
                }
                0.0
            }
            Tipo::Solto => {
                let f = self.espaco(macho, j.corte, p, -n, rf, alvo + FUNDO);
                if f - FUNDO < minimo {
                    return None;
                }
                f
            }
        };
        Some(Lugar { p, n, macho, femea, corte: j.corte, raio: r, fundo, fundo_macho, reto })
    }

    /// Até que profundidade (no máximo `max`) um furo de raio `r` fica com parede em volta.
    fn espaco(&self, i: usize, corte: u32, p: Vec3, n: Vec3, r: f32, max: f32) -> f32 {
        let (peca, bvh) = (&self.pecas[i], self.bvh[i].as_ref().unwrap());
        let mut bom = 0.0;
        let mut t = 0.4f32;
        loop {
            let t2 = t.min(max);
            let q = p + n * t2;
            let pele = bvh.perto_em(&peca.malha, q, r + PAREDE, |k| peca.classe[k as usize] != corte).is_some();
            // A própria tampa não pode dobrar e voltar por cima do furo.
            let tampa = bvh
                .perto_em(&peca.malha, q, r * 1.05, |k| {
                    let c = peca.malha.centro_tri(k as usize) - p;
                    peca.classe[k as usize] == corte && (c - n * c.dot(n)).length() > r * 1.6
                })
                .is_some();
            let outro = self.ocupado.iter().any(|(k, a, b, ro)| *k == i && distancia(q, &[*a, *b]).sqrt() < r + ro + PAREDE);
            if pele || tampa || outro || !bvh.dentro(&peca.malha, q) {
                return bom;
            }
            bom = t2;
            if t2 >= max {
                return bom;
            }
            t += 0.4;
        }
    }
}

/// Pontos na ordem dada, pulando os vizinhos muito próximos dos já escolhidos.
fn espalhar(v: &[Vec3], d: f32) -> Vec<Vec3> {
    let mut s: Vec<Vec3> = vec![];
    for &p in v {
        if s.iter().all(|q| q.distance(p) > d) {
            s.push(p);
            if s.len() >= 30 {
                break;
            }
        }
    }
    s
}

/// Pedaço da tampa em volta do ponto, visto ao longo da normal.
struct Retalho {
    tris: Vec<u32>,
    /// Contorno no sentido da peça.
    borda: Vec<u32>,
    x: DVec3,
    y: DVec3,
}

/// Triângulos do corte que o disco de raio `r` toca. `None` se o disco sai da tampa ou se ela
/// dobra demais ali. `fora` é a direção para fora da peça.
fn retalho(peca: &Peca, corte: u32, p: Vec3, fora: Vec3, r: f32) -> Option<Retalho> {
    let m = &peca.malha;
    let (o, n) = (p.as_dvec3(), fora.as_dvec3());
    let x = n.any_orthonormal_vector();
    let y = n.cross(x);
    let no = |k: u32| {
        let q = m.v[k as usize].as_dvec3() - o;
        DVec2::new(q.dot(x), q.dot(y))
    };
    // Vizinhança só dos triângulos deste corte que estão por perto.
    let mut perto: FxHashMap<u32, [u32; 3]> = FxHashMap::default();
    let mut lado: FxHashMap<(u32, u32), u32> = FxHashMap::default();
    for (i, f) in m.t.iter().enumerate() {
        if peca.classe[i] != corte {
            continue;
        }
        for k in 0..3 {
            lado.insert((f[k], f[(k + 1) % 3]), i as u32);
        }
        perto.insert(i as u32, *f);
    }
    let toca = |f: &[u32; 3]| distancia_tri(f.map(no)) < r as f64;
    let semente = *perto
        .iter()
        .filter(|(_, f)| distancia_tri(f.map(no)) == 0.0)
        .min_by(|a, b| {
            let h = |f: &[u32; 3]| f.iter().map(|&k| (m.v[k as usize] - p).dot(fora).abs()).fold(f32::INFINITY, f32::min);
            h(a.1).total_cmp(&h(b.1)).then(a.0.cmp(b.0))
        })?
        .0;
    let mut dentro: FxHashSet<u32> = FxHashSet::from_iter([semente]);
    let mut fila = vec![semente];
    let mut seg: FxHashMap<u32, u32> = FxHashMap::default();
    while let Some(i) = fila.pop() {
        let f = perto[&i];
        let [a, b, c] = f.map(no);
        // Precisa ser uma superfície sem dobra, vista de fora.
        let nt = m.normal2(i as usize).normalize_or_zero();
        if (b - a).perp_dot(c - a) <= 0.0 || nt.dot(fora) < 0.3 {
            return None;
        }
        for k in 0..3 {
            let (a, b) = (f[k], f[(k + 1) % 3]);
            match lado.get(&(b, a)) {
                Some(o) if toca(&perto[o]) => {
                    if dentro.insert(*o) {
                        fila.push(*o);
                    }
                }
                viz => {
                    // Borda do retalho; se for a borda da tampa, tem de estar fora do disco.
                    if viz.is_none() && distancia_seg(no(a), no(b)) < r as f64 {
                        return None;
                    }
                }
            }
        }
    }
    for i in &dentro {
        let f = perto[i];
        for k in 0..3 {
            let (a, b) = (f[k], f[(k + 1) % 3]);
            if !lado.get(&(b, a)).is_some_and(|o| dentro.contains(o)) && seg.insert(a, b).is_some() {
                return None;
            }
        }
    }
    let ini = *seg.keys().min()?;
    let mut borda = vec![ini];
    let mut k = seg[&ini];
    while k != ini {
        borda.push(k);
        k = *seg.get(&k)?;
        if borda.len() > seg.len() {
            return None;
        }
    }
    if borda.len() != seg.len() {
        return None;
    }
    let mut tris: Vec<u32> = dentro.into_iter().collect();
    tris.sort_unstable();
    Some(Retalho { tris, borda, x, y })
}

fn distancia_seg(a: DVec2, b: DVec2) -> f64 {
    let d = b - a;
    let t = (-a.dot(d) / d.length_squared().max(1e-18)).clamp(0.0, 1.0);
    (a + d * t).length()
}

/// Distância da origem ao triângulo no plano; zero se ela está dentro.
fn distancia_tri([a, b, c]: [DVec2; 3]) -> f64 {
    let s = [a.perp_dot(b), b.perp_dot(c), c.perp_dot(a)];
    if s.iter().all(|&x| x >= 0.0) || s.iter().all(|&x| x <= 0.0) {
        return 0.0;
    }
    distancia_seg(a, b).min(distancia_seg(b, c)).min(distancia_seg(c, a))
}

/// Contorno do pino como afastamentos a partir do centro, girando em volta de `n`.
fn perfil(n: Vec3, r: f32, reto: Option<f32>) -> Vec<Vec3> {
    let n = n.as_dvec3();
    let x = n.any_orthonormal_vector();
    let y = n.cross(x);
    let volta = std::f64::consts::TAU;
    let em = |x2: f64, y2: f64| (x * x2 + y * y2).as_vec3();
    let r = r as f64;
    match reto {
        None => (0..LADOS).map(|i| DVec2::from_angle(volta * i as f64 / LADOS as f64) * r).map(|p| em(p.x, p.y)).collect(),
        Some(c) => {
            // Arco grande e um lado reto em x = c.
            let a0 = (c as f64 / r).acos();
            (0..=LADOS).map(|i| DVec2::from_angle(a0 + (volta - 2.0 * a0) * i as f64 / LADOS as f64) * r).map(|p| em(p.x, p.y)).collect()
        }
    }
}

/// Abre o contorno `forma` na tampa e devolve os vértices novos, já na superfície, no
/// sentido anti-horário visto de fora da peça.
fn abrir(peca: &mut Peca, corte: u32, p: Vec3, fora: Vec3, forma: &[Vec3]) -> Option<(Vec<u32>, Vec<Vec3>)> {
    let r = forma.iter().map(|q| q.length()).fold(0.0, f32::max);
    let re = retalho(peca, corte, p, fora, r * 1.08)?;
    let (o, n) = (p.as_dvec3(), fora.as_dvec3());
    let plano = |q: DVec3| DVec2::new(q.dot(re.x), q.dot(re.y));
    let mut forma = forma.to_vec();
    let mut f2: Vec<DVec2> = forma.iter().map(|q| plano(q.as_dvec3())).collect();
    if (0..f2.len()).map(|i| f2[i].perp_dot(f2[(i + 1) % f2.len()])).sum::<f64>() < 0.0 {
        forma.reverse();
        f2.reverse();
    }
    let m = &peca.malha;
    // Altura da superfície em cada ponto do contorno.
    let alturas: Vec<f64> = f2
        .iter()
        .map(|q| {
            re.tris.iter().find_map(|&t| {
                let v = m.tri(t as usize).map(|k| k.as_dvec3() - o);
                let [a, b, c] = v.map(plano);
                let total = (b - a).perp_dot(c - a);
                let w = [(b - *q).perp_dot(c - *q), (c - *q).perp_dot(a - *q), (a - *q).perp_dot(b - *q)].map(|x| x / total);
                w.iter().all(|&x| x > -1e-6).then(|| (0..3).map(|i| w[i] * v[i].dot(n)).sum::<f64>())
            })
        })
        .collect::<Option<_>>()?;

    let (nb, nf) = (re.borda.len(), forma.len());
    let mut pts: Vec<DVec2> = re.borda.iter().map(|&k| plano(m.v[k as usize].as_dvec3() - o)).collect();
    pts.extend(f2.iter().rev());
    let comp = vec![1.0; nb + nf];
    let (v2, t) = triangular(&pts, &[nb, nf], &comp, None)?;
    if v2.len() != nb + nf {
        return None;
    }
    let base = m.v.len() as u32;
    let sai: FxHashSet<u32> = re.tris.iter().copied().collect();
    let mut i = 0;
    peca.malha.t.retain(|_| {
        i += 1;
        !sai.contains(&(i - 1))
    });
    i = 0;
    peca.classe.retain(|_| {
        i += 1;
        !sai.contains(&(i - 1))
    });
    for (q, h) in forma.iter().zip(&alturas) {
        peca.malha.v.push((o + q.as_dvec3() + n * *h).as_vec3());
    }
    let id = |k: u32| if (k as usize) < nb { re.borda[k as usize] } else { base + (nb + nf - 1 - k as usize) as u32 };
    for f in t {
        peca.malha.t.push(f.map(id));
        peca.classe.push(corte);
    }
    Some(((base..base + nf as u32).collect(), forma))
}

/// Parede e ponta a partir do contorno aberto: `cotas` são (distância ao longo de `dir`,
/// afastamentos do contorno) de cada anel.
fn puxar(peca: &mut Peca, mut anel: Vec<u32>, p: Vec3, cotas: &[(Vec3, Vec<Vec3>)]) {
    let n = anel.len();
    for (centro, forma) in cotas {
        let b = peca.malha.v.len() as u32;
        peca.malha.v.extend(forma.iter().map(|q| p + *centro + *q));
        for i in 0..n {
            let j = (i + 1) % n;
            peca.malha.t.extend([[anel[i], anel[j], b + j as u32], [anel[i], b + j as u32, b + i as u32]]);
        }
        anel = (b..b + n as u32).collect();
    }
    let c = peca.malha.v.len() as u32;
    peca.malha.v.push(p + cotas.last().unwrap().0);
    peca.malha.t.extend((0..n).map(|i| [anel[i], anel[(i + 1) % n], c]));
    peca.classe.resize(peca.malha.t.len(), PINO);
}

/// Faz o pino e o furo. Se algo não fechar, deixa as duas peças como estavam.
fn aplicar(pecas: &mut Vec<Peca>, l: &Lugar, op: &Opcoes) -> bool {
    let rf = l.raio + op.folga * 0.5;
    let reto = l.reto.then_some(l.raio * 0.6);
    let reto_f = reto.map(|c| c + op.folga * 0.5);
    let chanfro = (l.raio * 0.35).min(0.6);
    let encolher = |f: &[Vec3]| f.iter().map(|q| *q * (1.0 - chanfro / l.raio)).collect::<Vec<_>>();
    let furar = |peca: &Peca, fora: Vec3, fundo: f32| -> Option<Peca> {
        let mut q = peca.clone();
        let (anel, forma) = abrir(&mut q, l.corte, l.p, fora, &perfil(l.n, rf, reto_f))?;
        puxar(&mut q, anel, l.p, &[(-fora * fundo, forma)]);
        Some(q)
    };
    let Some(mut femea) = furar(&pecas[l.femea], -l.n, l.fundo + FUNDO) else { return false };
    let macho = match op.tipo {
        Tipo::Preso => (|| {
            let mut q = pecas[l.macho].clone();
            let (anel, forma) = abrir(&mut q, l.corte, l.p, l.n, &perfil(l.n, l.raio, reto))?;
            let ponta = encolher(&forma);
            puxar(&mut q, anel, l.p, &[(l.n * (l.fundo - chanfro), forma), (l.n * l.fundo, ponta)]);
            Some(q)
        })(),
        Tipo::Solto => furar(&pecas[l.macho], l.n, l.fundo_macho),
    };
    let Some(mut macho) = macho else { return false };
    let antes = pecas[l.macho].abertas + pecas[l.femea].abertas;
    femea.medir();
    macho.medir();
    if femea.abertas + macho.abertas > antes {
        return false;
    }
    if op.tipo == Tipo::Solto {
        let (cor, de, ate) = (macho.cor, -(l.fundo_macho - FUNDO), l.fundo);
        pecas.push(avulso(cor, l, &perfil(l.n, l.raio, reto), de, ate, chanfro, encolher));
    }
    pecas[l.femea] = femea;
    pecas[l.macho] = macho;
    true
}

/// Pino separado, com as duas pontas chanfradas.
fn avulso(cor: u16, l: &Lugar, forma: &[Vec3], de: f32, ate: f32, chanfro: f32, encolher: impl Fn(&[Vec3]) -> Vec<Vec3>) -> Peca {
    let ponta = encolher(forma);
    let mut p = Peca { nome: String::new(), cor, malha: Malha::default(), classe: vec![], pino: true, area: 0.0, volume: 0.0, metodo: Metodo::Auto, abertas: 0 };
    p.malha.v.push(l.p + l.n * de);
    p.malha.v.extend(ponta.iter().map(|q| l.p + l.n * de + *q));
    let n = forma.len() as u32;
    p.malha.t.extend((0..n).map(|i| [0, 1 + (i + 1) % n, 1 + i]));
    p.classe.resize(n as usize, PINO);
    puxar(&mut p, (1..=n).collect(), l.p, &[(l.n * (de + chanfro), forma.to_vec()), (l.n * (ate - chanfro), forma.to_vec()), (l.n * ate, ponta)]);
    p.medir();
    p
}

#[cfg(test)]
mod testes {
    use super::*;
    use crate::corte::{dividir, testes::esfera};
    use crate::plano::{cortar, peca_inteira, Plano};

    fn metades() -> (Vec<Peca>, f64) {
        let p = peca_inteira(esfera(40, |_| 0).malha, 0);
        (cortar(&p, &Plano { n: Vec3::new(0.2, 0.1, 1.0).normalize(), d: 1.0 }, 1).unwrap(), p.volume)
    }

    fn sadias(p: &[Peca]) {
        for x in p {
            assert_eq!(x.abertas, 0);
            assert!(x.volume > 0.0);
            assert_eq!(x.classe.len(), x.malha.t.len());
        }
    }

    #[test]
    fn dois_pinos_por_junta() {
        let (mut p, total) = metades();
        let op = Opcoes::default();
        let r = automaticos(&mut p, &[true; 2], &op);
        assert_eq!(r, Resumo { pinos: 2, juntas: 1, sem_espaco: 0 });
        sadias(&p);
        // O furo é maior que o pino: some um pouco de volume.
        let soma: f64 = p.iter().map(|x| x.volume).sum();
        assert!(soma < total && soma > total - 80.0, "{soma} {total}");
        // Repetir não põe mais pinos na mesma junta.
        assert_eq!(automaticos(&mut p, &[true; 2], &op).pinos, 0);
    }

    #[test]
    fn pino_avulso() {
        let (mut p, _) = metades();
        let op = Opcoes { tipo: Tipo::Solto, por_junta: 1, diametro: 4.0, ..Default::default() };
        assert_eq!(automaticos(&mut p, &[true; 2], &op).pinos, 1);
        sadias(&p);
        assert_eq!(p.len(), 3);
        assert!(p[2].pino);
        // Lado reto: menos que o cilindro inteiro.
        let h = 2.0 * 3.2 * 2.0;
        let cheio = std::f64::consts::PI * 4.0 * h;
        assert!(p[2].volume < cheio * 0.95 && p[2].volume > cheio * 0.75, "{} {cheio}", p[2].volume);
    }

    #[test]
    fn pino_entra_no_furo_sem_tocar() {
        let (mut p, _) = metades();
        automaticos(&mut p, &[true; 2], &Opcoes::default());
        for (a, b) in [(0, 1), (1, 0)] {
            let bv = Bvh::nova(&p[b].malha);
            for (i, t) in p[a].malha.t.iter().enumerate().filter(|x| p[a].classe[x.0] == PINO) {
                let _ = t;
                let c = p[a].malha.centro_tri(i);
                // Ponto da parede do pino: perto da tampa encosta; no resto há folga.
                let longe = (c.dot(Vec3::new(0.2, 0.1, 1.0).normalize()) - 1.0).abs() > 0.3;
                if longe {
                    let d = bv.perto_em(&p[b].malha, c, 5.0, |_| true).unwrap().0;
                    assert!(d > 0.12, "{d}");
                }
            }
        }
    }

    #[test]
    fn pelicula_curva_aceita_pino() {
        // Corte ondulado, como o de um pescoço pintado à mão.
        let m = esfera(60, |p| (p.z > 4.0 + (p.x * 0.3).sin() * 2.0) as u16);
        let op = crate::corte::Opcoes { metodo: Metodo::Pelicula, ..Default::default() };
        let mut p = dividir(&m, &Bvh::nova(&m.malha), &op, &|_| {}).0;
        let r = automaticos(&mut p, &[true; 2], &Opcoes::default());
        assert_eq!(r.sem_espaco, 0);
        assert!(r.pinos >= 1);
        sadias(&p);
        // E a peça com pino ainda pode ser cortada de novo.
        let q = cortar(&p[0], &Plano { n: Vec3::X, d: 0.0 }, 9).unwrap();
        sadias(&q);
    }

    #[test]
    fn por_clique() {
        let (mut p, _) = metades();
        let t = (0..p[0].malha.t.len()).find(|&t| p[0].classe[t] == 1 && p[0].malha.centro_tri(t).length() < 4.0).unwrap();
        let c = p[0].malha.centro_tri(t);
        em(&mut p, &[true; 2], 0, t as u32, c, &Opcoes::default()).unwrap();
        sadias(&p);
        let pele = p[0].classe.iter().position(|&c| c == PELE).unwrap();
        let c = p[0].malha.centro_tri(pele);
        assert!(em(&mut p, &[true; 2], 0, pele as u32, c, &Opcoes::default()).is_err());
    }
}
