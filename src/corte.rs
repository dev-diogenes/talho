//! Divide o modelo em peças fechadas, uma por região de cor.
//!
//! As regiões saem uma a uma, da menor para a maior. A superfície de corte criada para
//! fechar a peça é a mesma, virada, que fecha o corpo que ficou. Por isso as peças casam
//! mesmo onde três cores se encontram.

use crate::bvh::Bvh;
use crate::malha::{pontas, Cor, Malha, Modelo, NADA};
use crate::tampa::pelicula;
use glam::Vec3;
use rayon::prelude::*;
use rustc_hash::FxHashMap;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Metodo {
    /// Escolhe por região: película onde a peça tem corpo, encaixe onde é só pele.
    Auto,
    /// Corta de borda a borda com uma superfície lisa.
    Pelicula,
    /// Peça com espessura própria, encaixada num rebaixo do corpo.
    Encaixe,
}

#[derive(Clone, Copy, Debug)]
pub struct Opcoes {
    pub metodo: Metodo,
    /// Espessura do encaixe, em mm.
    pub profundidade: f32,
    /// Espaço entre a peça encaixada e o rebaixo, em mm.
    pub folga: f32,
    /// Manchas menores que isto (mm²) são absorvidas pela cor em volta.
    pub area_min: f32,
}

impl Default for Opcoes {
    fn default() -> Self {
        Opcoes { metodo: Metodo::Auto, profundidade: 2.0, folga: 0.15, area_min: 1.0 }
    }
}

/// Classe de um triângulo da peça: pele original, parede de pino ou fundo de encaixe.
/// Qualquer outro valor é o número da superfície de corte, igual nas duas peças que ela separa.
pub const PELE: u32 = 0;
pub const PINO: u32 = u32::MAX;
pub const ENCAIXE: u32 = u32::MAX - 1;

#[derive(Clone, Debug)]
pub struct Peca {
    pub nome: String,
    pub cor: u16,
    pub malha: Malha,
    /// Classe de cada triângulo.
    pub classe: Vec<u32>,
    /// Pino avulso, feito pelo programa.
    pub pino: bool,
    /// Área pintada, em mm².
    pub area: f32,
    pub volume: f64,
    /// `Pelicula`, `Encaixe`, ou `Auto` para o corpo que sobrou.
    pub metodo: Metodo,
    /// Arestas sem par; zero quando a peça está fechada.
    pub abertas: usize,
}

impl Peca {
    /// Refaz as medidas depois de mexer na malha.
    pub fn medir(&mut self) {
        self.abertas = self.malha.arestas_abertas();
        self.volume = self.malha.volume();
        self.area = (0..self.malha.t.len()).filter(|&i| self.classe[i] == PELE).map(|i| self.malha.area(i)).sum();
    }
}

/// Próximo número livre de superfície de corte.
pub fn proximo_corte<'a>(pecas: impl Iterator<Item = &'a Peca>) -> u32 {
    pecas.flat_map(|p| &p.classe).filter(|&&c| c < ENCAIXE).max().map_or(1, |c| c + 1)
}

/// Ordem da maior para a menor, com o nome de cada uma: o da cor, numerado se houver mais de
/// uma. Recebe (é pino avulso, cor, volume).
pub fn ordem_e_nomes(x: &[(bool, u16, f64)], paleta: &[Cor]) -> Vec<(usize, String)> {
    let mut ordem: Vec<usize> = (0..x.len()).collect();
    ordem.sort_by(|&a, &b| x[a].0.cmp(&x[b].0).then(x[b].2.total_cmp(&x[a].2)));
    let chave = |i: usize| if x[i].0 { None } else { Some(x[i].1) };
    let mut total: FxHashMap<Option<u16>, usize> = FxHashMap::default();
    ordem.iter().for_each(|&i| *total.entry(chave(i)).or_default() += 1);
    let mut conta: FxHashMap<Option<u16>, usize> = FxHashMap::default();
    ordem
        .into_iter()
        .map(|i| {
            let base = chave(i).map_or("Pino", |c| &paleta[c as usize].nome);
            let c = conta.entry(chave(i)).or_default();
            *c += 1;
            (i, if total[&chave(i)] == 1 { base.to_string() } else { format!("{base} {c}") })
        })
        .collect()
}

fn ordenar(pecas: &mut Vec<Peca>, paleta: &[Cor]) {
    let chaves: Vec<_> = pecas.iter().map(|p| (p.pino, p.cor, p.volume)).collect();
    let mut velhas: Vec<Option<Peca>> = std::mem::take(pecas).into_iter().map(Some).collect();
    pecas.extend(ordem_e_nomes(&chaves, paleta).into_iter().map(|(i, nome)| Peca { nome, ..velhas[i].take().unwrap() }));
}

/// Componentes conexas de mesmo rótulo: número da região de cada triângulo e o total.
pub fn regioes(rotulo: &[u16], viz: &[u32]) -> (Vec<u32>, usize) {
    let mut reg = vec![NADA; rotulo.len()];
    let mut n = 0;
    let mut pilha = vec![];
    for i in 0..rotulo.len() {
        if reg[i] != NADA {
            continue;
        }
        reg[i] = n;
        pilha.push(i);
        while let Some(t) = pilha.pop() {
            for &h in &viz[t * 3..t * 3 + 3] {
                if h != NADA {
                    let o = h as usize / 3;
                    if reg[o] == NADA && rotulo[o] == rotulo[i] {
                        reg[o] = n;
                        pilha.push(o);
                    }
                }
            }
        }
        n += 1;
    }
    (reg, n as usize)
}

/// Dá às manchas pequenas o rótulo vizinho com a maior borda comum.
/// Devolve quantas manchas sumiram.
pub fn limpar_manchas(m: &Malha, rotulo: &mut [u16], viz: &[u32], area_min: f32) -> usize {
    let mut total = 0;
    for _ in 0..8 {
        let (reg, n) = regioes(rotulo, viz);
        let mut area = vec![0.0f32; n];
        for (i, &r) in reg.iter().enumerate() {
            area[r as usize] += m.area(i);
        }
        let mut borda: FxHashMap<u32, Vec<(u16, f32)>> = FxHashMap::default();
        for h in 0..viz.len() as u32 {
            let (t, o) = (h as usize / 3, viz[h as usize]);
            if o == NADA || area[reg[t] as usize] >= area_min {
                continue;
            }
            // Só cede para uma região maior; senão duas manchas trocariam de cor entre si.
            let (eu, outra) = (reg[t], reg[o as usize / 3]);
            if (area[outra as usize], eu) <= (area[eu as usize], outra) {
                continue;
            }
            let (a, b) = pontas(&m.t, h);
            let l = m.v[a as usize].distance(m.v[b as usize]);
            let r = rotulo[o as usize / 3];
            let lista = borda.entry(reg[t]).or_default();
            match lista.iter_mut().find(|x| x.0 == r) {
                Some(x) => x.1 += l,
                None => lista.push((r, l)),
            }
        }
        if borda.is_empty() {
            break;
        }
        total += borda.len();
        let novo: FxHashMap<u32, u16> =
            borda.into_iter().map(|(r, l)| (r, l.into_iter().max_by(|a, b| a.1.total_cmp(&b.1)).unwrap().0)).collect();
        for (i, r) in reg.iter().enumerate() {
            if let Some(&n) = novo.get(r) {
                rotulo[i] = n;
            }
        }
    }
    total
}

struct Regiao {
    cor: u16,
    area: f32,
    /// Triângulos atuais: a pele pintada mais os rebaixos e películas já abertos nela.
    tris: Vec<u32>,
    /// A pele como se os rebaixos não existissem; dela sai o fundo do encaixe.
    pegada: Vec<[u32; 3]>,
    /// Quantos rebaixos já foram abertos, um dentro do outro, nesta região.
    nivel: u32,
}

struct Obra<'a> {
    v: Vec<Vec3>,
    t: Vec<[u32; 3]>,
    viz: Vec<u32>,
    dono: Vec<u32>,
    classe: Vec<u32>,
    cortes: u32,
    regs: Vec<Regiao>,
    op: Opcoes,
    original: &'a Malha,
    bvh: &'a Bvh,
}

/// Tampa pronta para colar: triângulos no sentido do corpo que fica.
struct Fecho {
    t: Vec<[u32; 3]>,
    /// Índices (na lista de meias-arestas da borda) que este fecho cobre.
    borda: Vec<u32>,
    classe: u32,
}

/// Devolve as peças e quantos fragmentos soltos (menores que `area_min`) foram descartados.
pub fn dividir(m: &Modelo, bvh: &Bvh, op: &Opcoes, progresso: &(dyn Fn(f32) + Sync)) -> (Vec<Peca>, usize) {
    let viz = m.malha.vizinhanca();
    let mut rotulo = m.rotulo.clone();
    limpar_manchas(&m.malha, &mut rotulo, &viz, op.area_min);
    let (dono, n) = regioes(&rotulo, &viz);
    let mut regs: Vec<Regiao> =
        (0..n).map(|_| Regiao { cor: 0, area: 0.0, tris: vec![], pegada: vec![], nivel: 0 }).collect();
    for (i, &r) in dono.iter().enumerate() {
        let g = &mut regs[r as usize];
        g.cor = rotulo[i];
        g.area += m.malha.area(i);
        g.tris.push(i as u32);
        g.pegada.push(m.malha.t[i]);
    }
    let mut ordem: Vec<u32> = (0..n as u32).collect();
    ordem.sort_by(|&a, &b| regs[a as usize].area.total_cmp(&regs[b as usize].area));
    let mut o = Obra {
        v: m.malha.v.clone(),
        t: m.malha.t.clone(),
        viz,
        classe: vec![PELE; dono.len()],
        cortes: 0,
        dono,
        regs,
        op: *op,
        original: &m.malha,
        bvh,
    };
    let mut pecas = Vec::with_capacity(n);
    let mut descartados = 0;
    for (k, &r) in ordem.iter().enumerate() {
        progresso(k as f32 / n as f32);
        let g = &o.regs[r as usize];
        if g.area < op.area_min && !g.tris.iter().flat_map(|&t| t * 3..t * 3 + 3).any(|h| o.viz[h as usize] != NADA && o.na_borda(h, r)) {
            descartados += 1;
            continue;
        }
        pecas.push(o.tirar(r));
    }
    // Conferência final, em paralelo.
    pecas.par_iter_mut().for_each(|p| {
        p.abertas = p.malha.arestas_abertas();
        p.volume = p.malha.volume();
    });
    ordenar(&mut pecas, &m.paleta);
    progresso(1.0);
    (pecas, descartados)
}

/// Monta uma malha só com os vértices usados pelos triângulos dados.
fn montar(t: &[[u32; 3]], pos: impl Fn(u32) -> Vec3) -> Malha {
    let mut local: FxHashMap<u32, u32> = FxHashMap::default();
    let mut m = Malha { v: vec![], t: Vec::with_capacity(t.len()) };
    for f in t {
        m.t.push(f.map(|k| {
            *local.entry(k).or_insert_with(|| {
                m.v.push(pos(k));
                m.v.len() as u32 - 1
            })
        }));
    }
    m
}

/// Divide ao meio as arestas que ligam dois vértices da borda por dentro da região, e põe um
/// ponto no meio do triângulo que é a região inteira.
fn dividir_pontes(v: &mut Vec<Vec3>, t: &[[u32; 3]], na_borda: &[bool], borda: &rustc_hash::FxHashSet<(u32, u32)>) -> Vec<[u32; 3]> {
    let mut meios: FxHashMap<(u32, u32), u32> = FxHashMap::default();
    let mut saida = Vec::with_capacity(t.len());
    for f in t {
        let mut m = [NADA; 3];
        for k in 0..3 {
            let (a, b) = (f[k], f[(k + 1) % 3]);
            let chave = (a.min(b), a.max(b));
            if na_borda[a as usize] && na_borda[b as usize] && !borda.contains(&chave) {
                m[k] = *meios.entry(chave).or_insert_with(|| {
                    v.push((v[chave.0 as usize] + v[chave.1 as usize]) * 0.5);
                    v.len() as u32 - 1
                });
            }
        }
        match m.iter().filter(|&&x| x != NADA).count() {
            0 if f.iter().all(|&k| na_borda[k as usize]) => {
                v.push(f.iter().map(|&k| v[k as usize]).sum::<Vec3>() / 3.0);
                let o = v.len() as u32 - 1;
                saida.extend((0..3).map(|k| [f[k], f[(k + 1) % 3], o]));
            }
            0 => saida.push(*f),
            3 => {
                saida.extend([[f[0], m[0], m[2]], [m[0], f[1], m[1]], [m[1], f[2], m[2]], m]);
            }
            1 => {
                let k = (0..3).find(|&k| m[k] != NADA).unwrap();
                let (a, b, c) = (f[k], f[(k + 1) % 3], f[(k + 2) % 3]);
                saida.extend([[a, m[k], c], [m[k], b, c]]);
            }
            _ => {
                let k = (0..3).find(|&k| m[k] == NADA).unwrap();
                let (a, b, c) = (f[k], f[(k + 1) % 3], f[(k + 2) % 3]);
                let (x, y) = (m[(k + 1) % 3], m[(k + 2) % 3]);
                saida.extend([[a, b, x], [a, x, y], [y, x, c]]);
            }
        }
    }
    saida
}

impl Obra<'_> {
    fn seguinte(h: u32) -> u32 {
        h - h % 3 + (h % 3 + 1) % 3
    }

    fn na_borda(&self, h: u32, r: u32) -> bool {
        let o = self.viz[h as usize];
        o == NADA || self.dono[o as usize / 3] != r
    }

    /// Contornos da região, sem vértice repetido dentro de cada um.
    fn contornos(&self, r: u32) -> Vec<Vec<u32>> {
        let borda: Vec<u32> =
            self.regs[r as usize].tris.iter().flat_map(|&t| t * 3..t * 3 + 3).filter(|&h| self.na_borda(h, r)).collect();
        let mut visto: rustc_hash::FxHashSet<u32> = Default::default();
        let mut saida = vec![];
        for &ini in &borda {
            if !visto.insert(ini) {
                continue;
            }
            let mut volta = vec![ini];
            let mut h = ini;
            loop {
                let mut g = Self::seguinte(h);
                while !self.na_borda(g, r) {
                    g = Self::seguinte(self.viz[g as usize]);
                }
                if !visto.insert(g) {
                    break;
                }
                volta.push(g);
                h = g;
            }
            // Quando o contorno passa duas vezes pelo mesmo vértice, vira dois contornos.
            let mut onde: FxHashMap<u32, usize> = FxHashMap::default();
            let mut pilha: Vec<u32> = vec![];
            for h in volta {
                let (a, b) = pontas(&self.t, h);
                onde.insert(a, pilha.len());
                pilha.push(h);
                if let Some(&i) = onde.get(&b) {
                    let laco = pilha.split_off(i);
                    for &g in &laco {
                        onde.remove(&pontas(&self.t, g).0);
                    }
                    saida.push(laco);
                }
            }
            if !pilha.is_empty() {
                saida.push(pilha);
            }
        }
        saida
    }

    fn tirar(&mut self, r: u32) -> Peca {
        let contornos = self.contornos(r);
        let g = &self.regs[r as usize];
        let tris: Vec<[u32; 3]> = g.tris.iter().map(|&t| self.t[t as usize]).collect();
        let mut classe: Vec<u32> = g.tris.iter().map(|&t| self.classe[t as usize]).collect();
        let (cor, area) = (g.cor, g.area);
        let nova = |malha, classe, metodo| Peca { nome: String::new(), cor, malha, classe, pino: false, area, volume: 0.0, metodo, abertas: 0 };

        // Películas de todos os contornos (também servem para fechar furos do original).
        let n_antes = self.v.len();
        let mut fechos = vec![];
        let mut interna = vec![]; // a borda toca outra região?
        for c in &contornos {
            let borda: Vec<u32> = c.clone();
            self.cortes += 1;
            let classe = self.cortes;
            interna.push(borda.iter().any(|&h| self.viz[h as usize] != NADA));
            if c.len() < 3 {
                fechos.push(Fecho { t: vec![], borda, classe });
                continue;
            }
            let ids: Vec<u32> = c.iter().map(|&h| pontas(&self.t, h).0).collect();
            let pts: Vec<Vec3> = ids.iter().map(|&k| self.v[k as usize]).collect();
            let tampa = pelicula(&pts);
            let (n, b) = (ids.len() as u32, self.v.len() as u32);
            self.v.extend(&tampa.novos);
            let t = tampa.t.iter().map(|f| f.map(|k| if k < n { ids[k as usize] } else { b + k - n })).collect();
            fechos.push(Fecho { t, borda, classe });
        }
        let mut peca = tris;
        peca.extend(fechos.iter().flat_map(|f| &f.t).map(|f| [f[0], f[2], f[1]]));
        classe.extend(fechos.iter().flat_map(|f| std::iter::repeat_n(f.classe, f.t.len())));

        if !interna.iter().any(|&x| x) {
            // Última região deste corpo: é o que sobrou.
            return nova(montar(&peca, |k| self.v[k as usize]), classe, Metodo::Auto);
        }
        let encaixar = match self.op.metodo {
            Metodo::Encaixe => true,
            Metodo::Pelicula => false,
            Metodo::Auto => self.melhor_encaixe(&peca, &fechos, n_antes, area),
        };
        if encaixar {
            if let Some((malha, fecho)) = self.encaixe(r, &contornos) {
                classe.truncate(self.regs[r as usize].tris.len());
                classe.resize(malha.t.len(), ENCAIXE);
                let k = self.vizinha(&fecho.borda, r);
                let nivel = self.regs[r as usize].nivel + 1;
                let pegada = std::mem::take(&mut self.regs[r as usize].pegada);
                if let Some(k) = k {
                    self.colar(fecho, k);
                    let g = &mut self.regs[k as usize];
                    g.pegada.extend(pegada);
                    g.nivel = g.nivel.max(nivel);
                }
                return nova(malha, classe, Metodo::Encaixe);
            }
        }
        let malha = montar(&peca, |k| self.v[k as usize]);
        for (f, interna) in fechos.into_iter().zip(interna) {
            if !interna {
                continue;
            }
            if let Some(k) = self.vizinha(&f.borda, r) {
                self.regs[k as usize].pegada.extend(&f.t);
                self.colar(f, k);
            }
        }
        nova(malha, classe, Metodo::Pelicula)
    }

    /// Região vizinha com a maior borda comum.
    fn vizinha(&self, borda: &[u32], r: u32) -> Option<u32> {
        let mut l: FxHashMap<u32, f32> = FxHashMap::default();
        for &h in borda {
            let o = self.viz[h as usize];
            if o == NADA || self.dono[o as usize / 3] == r {
                continue;
            }
            let (a, b) = pontas(&self.t, h);
            *l.entry(self.dono[o as usize / 3]).or_default() += self.v[a as usize].distance(self.v[b as usize]) + 1e-9;
        }
        l.into_iter().max_by(|a, b| a.1.total_cmp(&b.1).then(b.0.cmp(&a.0))).map(|x| x.0)
    }

    /// Cola o fecho no corpo que ficou, como parte da região `k`.
    fn colar(&mut self, f: Fecho, k: u32) {
        let base = self.t.len() as u32;
        let mut soltas: FxHashMap<(u32, u32), Vec<u32>> = FxHashMap::default();
        for (i, t) in f.t.iter().enumerate() {
            for j in 0..3 {
                soltas.entry((t[j], t[(j + 1) % 3])).or_default().push((base + i as u32) * 3 + j as u32);
            }
        }
        for (i, t) in f.t.iter().enumerate() {
            self.t.push(*t);
            self.dono.push(k);
            self.classe.push(f.classe);
            self.regs[k as usize].tris.push(base + i as u32);
            self.viz.extend([NADA; 3]);
        }
        // Primeiro a borda: o fecho ocupa o lugar da peça que saiu.
        for &h in &f.borda {
            let o = self.viz[h as usize];
            let (a, b) = pontas(&self.t, h);
            if o == NADA {
                continue;
            }
            match soltas.get_mut(&(a, b)).and_then(Vec::pop) {
                Some(n) => {
                    self.viz[n as usize] = o;
                    self.viz[o as usize] = n;
                }
                None => {
                    // Contorno de duas arestas: os dois vizinhos se encontram.
                    let par = f.borda.iter().map(|&g| (g, pontas(&self.t, g))).find(|x| x.1 == (b, a));
                    self.viz[o as usize] = par.map_or(NADA, |x| self.viz[x.0 as usize]);
                }
            }
        }
        // Depois as arestas internas do fecho.
        let chaves: Vec<(u32, u32)> = soltas.keys().filter(|k| k.0 < k.1).copied().collect();
        for (a, b) in chaves {
            while let Some(x) = soltas.get_mut(&(a, b)).and_then(Vec::pop) {
                let Some(y) = soltas.get_mut(&(b, a)).and_then(Vec::pop) else { break };
                self.viz[x as usize] = y;
                self.viz[y as usize] = x;
            }
        }
    }

    /// A película dá uma peça ruim (fina demais ou saindo do corpo)?
    fn melhor_encaixe(&self, peca: &[[u32; 3]], fechos: &[Fecho], n_antes: usize, area: f32) -> bool {
        let tri = |t: &[u32; 3]| t.map(|k| self.v[k as usize]);
        let a_tampa: f32 = fechos
            .iter()
            .flat_map(|f| &f.t)
            .map(|t| {
                let [a, b, c] = tri(t);
                (b - a).cross(c - a).length() * 0.5
            })
            .sum();
        let o = self.v[peca[0][0] as usize];
        let vol: f64 = peca
            .iter()
            .map(|t| {
                let [a, b, c] = tri(t).map(|p| (p - o).as_dvec3());
                a.dot(b.cross(c)) / 6.0
            })
            .sum();
        // Arestas internas da película que atravessam a pele do modelo.
        let arestas: Vec<(Vec3, Vec3)> = fechos
            .iter()
            .flat_map(|f| &f.t)
            .flat_map(|t| (0..3).map(move |k| (t[k], t[(k + 1) % 3])))
            .filter(|&(a, b)| a < b && a as usize >= n_antes)
            .map(|(a, b)| (self.v[a as usize], self.v[b as usize]))
            .collect();
        let furos = arestas.par_iter().filter(|(a, b)| self.bvh.raio(self.original, *a, *b - *a, 0.0, 1.0).is_some()).count();
        let passo = (arestas.len() / 60).max(1);
        let amostra: Vec<Vec3> = arestas.iter().step_by(passo).map(|x| x.0).collect();
        let fora = amostra.par_iter().filter(|p| !self.bvh.dentro(self.original, **p)).count();
        if vol <= 0.0 || fora * 12 > amostra.len() {
            return true;
        }
        // Região que envolve um volume (mão, chapéu) tem tampa bem menor que a pele.
        let envolve = a_tampa < area * 0.5;
        let espessura = vol as f32 / area.max(1e-6);
        !envolve && (espessura < self.op.profundidade * 0.5 || furos * 100 > arestas.len())
    }

    /// Peça com espessura própria e o rebaixo correspondente. O rebaixo é escareado: nasce
    /// na borda e afunda aos poucos, sem parede reta.
    fn encaixe(&mut self, r: u32, contornos: &[Vec<u32>]) -> Option<(Malha, Fecho)> {
        let op = self.op;
        let g = &self.regs[r as usize];
        let borda: Vec<u32> = contornos.iter().flatten().copied().collect();
        // Numeração local dos vértices da pegada.
        let mut local: FxHashMap<u32, u32> = FxHashMap::default();
        let mut ids = vec![];
        let peg: Vec<[u32; 3]> = g
            .pegada
            .iter()
            .map(|t| {
                t.map(|k| {
                    *local.entry(k).or_insert_with(|| {
                        ids.push(k);
                        ids.len() as u32 - 1
                    })
                })
            })
            .collect();
        let mut pele = Malha { v: ids.iter().map(|&k| self.v[k as usize]).collect(), t: peg };
        let mut na_borda = vec![false; pele.v.len()];
        let mut arestas_borda: rustc_hash::FxHashSet<(u32, u32)> = Default::default();
        for &h in &borda {
            let (p, q) = pontas(&self.t, h);
            let (p, q) = (*local.get(&p)?, *local.get(&q)?);
            na_borda[p as usize] = true;
            na_borda[q as usize] = true;
            arestas_borda.insert((p.min(q), p.max(q)));
        }
        // Na borda o fundo encosta na pele. Triângulo só com vértices de borda ficaria sem
        // espessura, então o fundo ganha um ponto no meio das arestas que cruzam a região.
        pele.t = dividir_pontes(&mut pele.v, &pele.t, &na_borda, &arestas_borda);
        na_borda.resize(pele.v.len(), false);

        let csr = Csr::novo(&pele);
        let mut nor = pele.normais_vertices();
        for _ in 0..4 {
            nor = csr.media(&nor, 1.0).into_iter().map(Vec3::normalize_or_zero).collect();
        }
        // Rebaixo dentro de rebaixo vai mais fundo e desce mais depressa, para os fundos
        // não coincidirem.
        let nivel = g.nivel as f32;
        let alvo = op.profundidade * (1.0 + nivel);
        let fator = 0.75 - 0.3 * 0.5f32.powf(nivel);
        let rampa = (1.0 + 0.3 * nivel).min(2.2);
        let mut prof: Vec<f32> = (0..pele.v.len())
            .into_par_iter()
            .map(|i| if na_borda[i] { 0.0 } else { alvo.min(self.esfera(pele.v[i], nor[i], alvo / fator) * fator) })
            .collect();
        // A profundidade não muda mais depressa que a rampa.
        let mut fila: std::collections::BinaryHeap<std::cmp::Reverse<(u32, u32)>> =
            prof.iter().enumerate().map(|(i, p)| std::cmp::Reverse((p.to_bits(), i as u32))).collect();
        while let Some(std::cmp::Reverse((b, i))) = fila.pop() {
            let d = f32::from_bits(b);
            if d > prof[i as usize] {
                continue;
            }
            for &k in csr.de(i as usize) {
                let e = d + rampa * pele.v[i as usize].distance(pele.v[k as usize]);
                if e < prof[k as usize] {
                    prof[k as usize] = e;
                    fila.push(std::cmp::Reverse((e.to_bits(), k)));
                }
            }
        }
        let fundo: Vec<Vec3> = (0..pele.v.len()).map(|i| pele.v[i] - nor[i] * prof[i]).collect();

        // Rebaixo no corpo: o fundo, com o mesmo sentido da pele, preso aos vértices da borda.
        let b = self.v.len() as u32;
        let id = |k: u32| if na_borda[k as usize] { ids[k as usize] } else { k + b };
        let reb: Vec<[u32; 3]> = pele.t.iter().map(|t| t.map(id)).collect();

        // A peça: a pele de verdade, mais o fundo virado, com a folga descontada.
        let mut tris: Vec<[u32; 3]> = g.tris.iter().map(|&t| self.t[t as usize]).collect();
        tris.extend(reb.iter().map(|t| [t[0], t[2], t[1]]));
        // Como o rebaixo é escareado, subir o fundo já afasta a peça dos lados também.
        let malha = montar(&tris, |k| {
            if k < b {
                return self.v[k as usize];
            }
            let i = (k - b) as usize;
            fundo[i] + nor[i] * op.folga.min(prof[i] * 0.4)
        });
        if malha.arestas_abertas() > 0 {
            return None;
        }
        self.v.extend(fundo);
        Some((malha, Fecho { t: reb, borda, classe: ENCAIXE }))
    }

    /// Raio da maior esfera que encosta na pele em `p` por dentro, sem atravessar a
    /// superfície (até `max`).
    fn esfera(&self, p: Vec3, n: Vec3, max: f32) -> f32 {
        let mut r = max;
        for _ in 0..12 {
            let c = p - n * r;
            let Some((d, q)) = self.bvh.perto(self.original, c, r * 0.999) else { break };
            let pq = p - q;
            let h = pq.dot(n);
            if d >= r * 0.995 || h <= 1e-6 {
                break;
            }
            let novo = (pq.length_squared() / (2.0 * h)).min(r);
            // Toque quase no mesmo lugar é só rugosidade da malha.
            let c2 = p - n * novo;
            if (p - c2).angle_between(q - c2) < 0.6 {
                break;
            }
            r = novo;
        }
        r
    }
}

/// Vizinhos de cada vértice, em vetor corrido.
pub struct Csr {
    ini: Vec<u32>,
    viz: Vec<u32>,
}

impl Csr {
    pub fn novo(m: &Malha) -> Self {
        // Cada aresta entra nos dois sentidos; em malha fechada cada vizinho aparece duas
        // vezes, o que não muda a média.
        let mut ini = vec![0u32; m.v.len() + 1];
        for t in &m.t {
            for &k in t {
                ini[k as usize + 1] += 2;
            }
        }
        for i in 1..ini.len() {
            ini[i] += ini[i - 1];
        }
        let mut pos = ini.clone();
        let mut viz = vec![0; *ini.last().unwrap() as usize];
        for t in &m.t {
            for k in 0..3 {
                for j in [1, 2] {
                    let p = &mut pos[t[k] as usize];
                    viz[*p as usize] = t[(k + j) % 3];
                    *p += 1;
                }
            }
        }
        Csr { ini, viz }
    }

    pub fn de(&self, i: usize) -> &[u32] {
        &self.viz[self.ini[i] as usize..self.ini[i + 1] as usize]
    }

    /// Média de cada vértice com os vizinhos. `peso` = quanto o próprio valor conta.
    pub fn media<T>(&self, x: &[T], peso: f32) -> Vec<T>
    where
        T: Copy + Send + Sync + std::ops::Add<Output = T> + std::ops::Mul<f32, Output = T>,
    {
        (0..x.len())
            .into_par_iter()
            .map(|i| {
                let v = self.de(i);
                if v.is_empty() {
                    return x[i];
                }
                let mut s = x[v[0] as usize];
                for &k in &v[1..] {
                    s = s + x[k as usize];
                }
                (s * (1.0 / v.len() as f32) + x[i] * peso) * (1.0 / (1.0 + peso))
            })
            .collect()
    }
}

#[cfg(test)]
pub mod testes {
    use super::*;
    use crate::malha::{cor_automatica, Cor};

    /// Esfera de raio 20 com cores dadas por uma função da posição.
    pub fn esfera(n: usize, cor: impl Fn(Vec3) -> u16) -> Modelo {
        let mut m = Malha::default();
        // Cubo inflado: triângulos de tamanho parecido, sem polos.
        for (u, w) in [(Vec3::X, Vec3::Y), (Vec3::Y, Vec3::Z), (Vec3::Z, Vec3::X)] {
            for s in [1.0, -1.0] {
                let z = u.cross(w) * s;
                let p = |i: usize, j: usize| {
                    let f = |k: usize| ((k as f32 / n as f32 - 0.5) * std::f32::consts::FRAC_PI_2).tan();
                    let q = (z + u * f(i) * s + w * f(j)).normalize() * 20.0;
                    (q * 4096.0).round() / 4096.0
                };
                for i in 0..n {
                    for j in 0..n {
                        let b = m.v.len() as u32;
                        m.v.extend([p(i, j), p(i + 1, j), p(i + 1, j + 1), p(i, j + 1)]);
                        m.t.extend([[b, b + 1, b + 2], [b, b + 2, b + 3]]);
                    }
                }
            }
        }
        m.soldar();
        assert_eq!(m.arestas_abertas(), 0);
        assert!(m.volume() > 0.0);
        let rotulo: Vec<u16> = (0..m.t.len()).map(|i| cor(m.centro_tri(i))).collect();
        let k = *rotulo.iter().max().unwrap() as usize + 1;
        let paleta = (0..k).map(|i| Cor { nome: format!("Cor {i}"), rgb: cor_automatica(i) }).collect();
        Modelo { malha: m, rotulo, paleta }
    }

    fn conferir(m: &Modelo, op: Opcoes, pecas: usize) -> Vec<Peca> {
        let p = dividir(m, &Bvh::nova(&m.malha), &op, &|_| {}).0;
        assert_eq!(p.len(), pecas);
        for x in &p {
            assert_eq!(x.abertas, 0, "{} aberta", x.nome);
            assert!(x.volume > 0.0, "{} com volume {}", x.nome, x.volume);
        }
        if op.folga == 0.0 {
            let soma: f64 = p.iter().map(|x| x.volume).sum();
            let total = m.malha.volume();
            assert!((soma - total).abs() < total * 1e-4, "{soma} x {total}");
        }
        p
    }

    fn op(metodo: Metodo, folga: f32) -> Opcoes {
        Opcoes { metodo, folga, ..Default::default() }
    }

    #[test]
    fn metades_por_pelicula() {
        let m = esfera(40, |p| (p.z > 0.0) as u16);
        let p = conferir(&m, op(Metodo::Auto, 0.0), 2);
        assert!(p.iter().any(|x| x.metodo == Metodo::Pelicula));
        assert!((p[0].volume / p[1].volume - 1.0).abs() < 0.1);
        // As duas peças conhecem a mesma superfície de corte.
        let corte = |x: &Peca| x.classe.iter().filter(|&&c| c == 1).count();
        assert!(corte(&p[0]) > 10 && corte(&p[0]) == corte(&p[1]));
        assert!(p.iter().all(|x| x.classe.len() == x.malha.t.len()));
    }

    #[test]
    fn mancha_rasa_vira_encaixe() {
        let m = esfera(60, |p| (p.z > 19.0) as u16);
        let p = conferir(&m, op(Metodo::Auto, 0.0), 2);
        assert_eq!(p[1].metodo, Metodo::Encaixe);
        let esp = p[1].volume / p[1].area as f64;
        assert!(esp > 0.9 && esp < 2.0, "espessura {esp}");
        let q = conferir(&m, op(Metodo::Auto, 0.2), 2);
        assert!(q[1].volume < p[1].volume * 0.95);
    }

    #[test]
    fn cinto_separa_em_tres() {
        let m = esfera(40, |p| (p.z.abs() < 6.0) as u16);
        conferir(&m, op(Metodo::Pelicula, 0.0), 3);
    }

    #[test]
    fn olho_dentro_de_olho() {
        let m = esfera(80, |p| if p.z > 19.6 { 2 } else if p.z > 18.0 { 1 } else { 0 });
        for metodo in [Metodo::Auto, Metodo::Encaixe, Metodo::Pelicula] {
            conferir(&m, op(metodo, 0.0), 3);
            conferir(&m, op(metodo, 0.15), 3);
        }
    }

    #[test]
    fn tres_cores_no_mesmo_ponto() {
        let m = esfera(50, |p| {
            let a = p.y.atan2(p.x);
            if a > 1.0 { 2 } else if a > -1.0 { 1 } else { 0 }
        });
        for metodo in [Metodo::Auto, Metodo::Encaixe, Metodo::Pelicula] {
            conferir(&m, op(metodo, 0.0), 3);
        }
    }

    #[test]
    fn xadrez_com_vertices_compartilhados() {
        let m = esfera(40, |p| ((p.x / 7.0).floor() as i32 + (p.y / 7.0).floor() as i32 + (p.z / 7.0).floor() as i32).rem_euclid(2) as u16);
        for metodo in [Metodo::Encaixe, Metodo::Pelicula] {
            let p = dividir(&m, &Bvh::nova(&m.malha), &op(metodo, 0.0), &|_| {}).0;
            assert!(p.len() > 10);
            assert!(p.iter().all(|x| x.abertas == 0), "{metodo:?}");
        }
    }

    #[test]
    fn manchas_pequenas_somem() {
        let mut m = esfera(40, |p| (p.z > 0.0) as u16);
        m.rotulo[5] ^= 1;
        m.rotulo[999] ^= 1;
        conferir(&m, op(Metodo::Auto, 0.0), 2);
    }
}
