//! Detecção de bordas: separa a superfície em partes, parando nos vales (onde a roupa
//! encontra a pele, o braço encontra o tronco) ou nas quinas vivas de peças mecânicas.

use crate::corte::Csr;
use crate::malha::{pontas, Malha, NADA};
use glam::Vec3;
use rayon::prelude::*;
use rustc_hash::FxHashMap;
use std::cmp::Reverse;
use std::collections::BinaryHeap;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Modo {
    /// Vales da superfície; para figuras e formas orgânicas.
    Vales,
    /// Ângulo entre faces; para peças de quina viva.
    Quinas,
}

#[derive(Clone, Copy, Debug)]
pub struct Opcoes {
    pub modo: Modo,
    /// 0 = poucas partes grandes, 1 = muitas partes.
    pub detalhe: f32,
    /// Largura do vale procurado, em mm.
    pub escala: f32,
    /// Ângulo mínimo da quina, em graus (modo Quinas).
    pub angulo: f32,
    /// Partes menores que isto (mm²) se juntam à vizinha.
    pub area_min: f32,
}

/// Profundidade dos vales em cada vértice: positiva onde a superfície em volta está mais
/// alta que o ponto, na escala pedida.
pub fn vales(m: &Malha, escala: f32) -> Vec<f32> {
    let csr = Csr::novo(m);
    let amostra = m.t.len().min(20_000).max(1);
    let passo = (m.t.len() / amostra).max(1);
    let media = (0..m.t.len()).step_by(passo).map(|i| m.tri(i)).map(|[a, b, _]| a.distance(b)).sum::<f32>()
        / m.t.len().div_ceil(passo) as f32;
    let voltas = ((escala / media.max(1e-6)).powi(2) * 1.5).clamp(3.0, 150.0) as usize;
    let mut p = m.v.clone();
    for _ in 0..voltas {
        p = csr.media(&p, 0.5);
    }
    let nor = m.normais_vertices();
    let mut c: Vec<f32> = (0..m.v.len()).into_par_iter().map(|i| (p[i] - m.v[i]).dot(nor[i]) / escala).collect();
    for _ in 0..2 {
        c = csr.media(&c, 1.0);
    }
    c
}

/// Número da parte de cada triângulo e o total de partes.
pub fn detectar(m: &Malha, viz: &[u32], op: &Opcoes) -> (Vec<u32>, usize) {
    detectar_com(m, viz, op, None)
}

/// Só nos triângulos `tris`, com os vales do modelo inteiro já calculados. Serve à prévia:
/// custa o tamanho da região, não o do modelo. Devolve a parte de cada item de `tris`.
pub fn detectar_em(m: &Malha, viz: &[u32], tris: &[u32], op: &Opcoes, vales: Option<&[f32]>) -> (Vec<u32>, usize) {
    let mut local = vec![NADA; m.t.len()];
    tris.iter().enumerate().for_each(|(i, &t)| local[t as usize] = i as u32);
    let sub = Malha { v: m.v.clone(), t: tris.iter().map(|&t| m.t[t as usize]).collect() };
    let sv: Vec<u32> = tris
        .iter()
        .flat_map(|&t| t * 3..t * 3 + 3)
        .map(|h| match viz[h as usize] {
            NADA => NADA,
            o => match local[o as usize / 3] {
                NADA => NADA,
                k => k * 3 + o % 3,
            },
        })
        .collect();
    detectar_com(&sub, &sv, op, vales)
}

fn detectar_com(m: &Malha, viz: &[u32], op: &Opcoes, prontos: Option<&[f32]>) -> (Vec<u32>, usize) {
    let comprimento = |h: u32| {
        let (a, b) = pontas(&m.t, h);
        m.v[a as usize].distance(m.v[b as usize])
    };
    // Força de cada aresta como fronteira, e as partes iniciais.
    let (forca, mut parte, limite): (Vec<f32>, Vec<u32>, f32) = match op.modo {
        Modo::Quinas => {
            let nor: Vec<Vec3> = (0..m.t.len()).into_par_iter().map(|i| m.normal2(i).normalize_or_zero()).collect();
            let forca: Vec<f32> = (0..viz.len())
                .into_par_iter()
                .map(|h| if viz[h] == NADA { 0.0 } else { nor[h / 3].angle_between(nor[viz[h] as usize / 3]).to_degrees() })
                .map(|a| if a.is_finite() { a } else { 0.0 })
                .collect();
            let parte = inundar(m.t.len(), viz, |h| forca[h as usize] < op.angulo);
            (forca, parte, 0.0)
        }
        Modo::Vales => {
            let feitos;
            let c = match prontos {
                Some(c) => c,
                None => {
                    feitos = vales(m, op.escala);
                    &feitos[..]
                }
            };
            let ct: Vec<f32> = m.t.par_iter().map(|t| t.iter().map(|&k| c[k as usize].max(0.0)).sum::<f32>() / 3.0).collect();
            let forca: Vec<f32> = (0..viz.len() as u32)
                .into_par_iter()
                .map(|h| {
                    let (a, b) = pontas(&m.t, h);
                    (c[a as usize] + c[b as usize]).max(0.0) * 0.5
                })
                .collect();
            let d = 1.0 - op.detalhe.clamp(0.0, 1.0);
            (forca, bacias(&ct, viz), 0.004 + 0.16 * d * d)
        }
    };
    let n = parte.iter().max().map_or(0, |k| *k as usize + 1);
    let mut area = vec![0.0f32; n];
    for (i, &p) in parte.iter().enumerate() {
        area[p as usize] += m.area(i);
    }
    let mut adj: Vec<FxHashMap<u32, (f32, f32)>> = vec![Default::default(); n];
    for h in 0..viz.len() as u32 {
        let o = viz[h as usize];
        if o == NADA {
            continue;
        }
        let (a, b) = (parte[h as usize / 3], parte[o as usize / 3]);
        if a != b {
            let l = comprimento(h) + 1e-9;
            let x = adj[a as usize].entry(b).or_default();
            x.0 += l;
            x.1 += l * forca[h as usize];
        }
    }
    let mut g = Grafo { pai: (0..n as u32).collect(), area, adj };
    g.juntar(|_, f| f < limite, false);
    g.juntar(|a, _| a < op.area_min, true);

    let mut novo = vec![NADA; n];
    let mut k = 0;
    for p in &mut parte {
        let r = g.raiz(*p) as usize;
        if novo[r] == NADA {
            novo[r] = k;
            k += 1;
        }
        *p = novo[r];
    }
    (parte, k as usize)
}

fn inundar(n: usize, viz: &[u32], passa: impl Fn(u32) -> bool) -> Vec<u32> {
    let mut parte = vec![NADA; n];
    let mut k = 0;
    let mut pilha = vec![];
    for i in 0..n {
        if parte[i] != NADA {
            continue;
        }
        parte[i] = k;
        pilha.push(i);
        while let Some(t) = pilha.pop() {
            for h in t * 3..t * 3 + 3 {
                let o = viz[h];
                if o != NADA && parte[o as usize / 3] == NADA && passa(h as u32) {
                    parte[o as usize / 3] = k;
                    pilha.push(o as usize / 3);
                }
            }
        }
        k += 1;
    }
    parte
}

/// Divisor de águas: as partes crescem das áreas planas e se encontram no fundo dos vales.
fn bacias(c: &[f32], viz: &[u32]) -> Vec<u32> {
    let mut parte = vec![NADA; c.len()];
    let mut k = 0;
    let mut fila: BinaryHeap<Reverse<(u32, u32)>> = BinaryHeap::new();
    let mut ordem: Vec<u32> = (0..c.len() as u32).collect();
    ordem.par_sort_unstable_by(|&a, &b| c[a as usize].total_cmp(&c[b as usize]).then(a.cmp(&b)));
    // Valores não negativos: os bits de um f32 mantêm a ordem.
    let bits = |t: usize| c[t].to_bits();
    let mut i = 0;
    while i < ordem.len() {
        // Inunda até o nível atual antes de abrir uma parte nova.
        let nivel = bits(ordem[i] as usize);
        while let Some(&Reverse((b, t))) = fila.peek() {
            if b > nivel {
                break;
            }
            fila.pop();
            crescer(t as usize, &mut parte, viz, &mut fila, &bits);
        }
        let t = ordem[i] as usize;
        if parte[t] == NADA {
            parte[t] = k;
            k += 1;
            crescer(t, &mut parte, viz, &mut fila, &bits);
        }
        i += 1;
    }
    parte
}

fn crescer(t: usize, parte: &mut [u32], viz: &[u32], fila: &mut BinaryHeap<Reverse<(u32, u32)>>, bits: &impl Fn(usize) -> u32) {
    for &h in &viz[t * 3..t * 3 + 3] {
        if h != NADA {
            let o = h as usize / 3;
            if parte[o] == NADA {
                parte[o] = parte[t];
                fila.push(Reverse((bits(o), o as u32)));
            }
        }
    }
}

struct Grafo {
    pai: Vec<u32>,
    area: Vec<f32>,
    /// Vizinha → (comprimento da fronteira, soma de força × comprimento).
    adj: Vec<FxHashMap<u32, (f32, f32)>>,
}

impl Grafo {
    fn raiz(&mut self, mut a: u32) -> u32 {
        while self.pai[a as usize] != a {
            self.pai[a as usize] = self.pai[self.pai[a as usize] as usize];
            a = self.pai[a as usize];
        }
        a
    }

    /// Une partes vizinhas, da fronteira mais fraca para a mais forte, enquanto `pode`
    /// aceitar (área da menor, força). Com `so_melhor`, cada parte só se une pela sua
    /// fronteira mais fraca.
    fn juntar(&mut self, pode: impl Fn(f32, f32) -> bool, so_melhor: bool) {
        let forca = |x: &(f32, f32)| x.1 / x.0;
        let mut fila: BinaryHeap<Reverse<(u32, u32, u32)>> = BinaryHeap::new();
        let por = |g: &Grafo, a: u32, fila: &mut BinaryHeap<Reverse<(u32, u32, u32)>>| {
            let ad = &g.adj[a as usize];
            if so_melhor {
                if let Some((&b, x)) = ad.iter().min_by(|x, y| forca(x.1).total_cmp(&forca(y.1)).then(x.0.cmp(y.0))) {
                    fila.push(Reverse((forca(x).to_bits(), a, b)));
                }
            } else {
                for (&b, x) in ad {
                    fila.push(Reverse((forca(x).to_bits(), a, b)));
                }
            }
        };
        for a in 0..self.pai.len() as u32 {
            if self.pai[a as usize] == a {
                por(self, a, &mut fila);
            }
        }
        while let Some(Reverse((f, a, b))) = fila.pop() {
            if self.pai[a as usize] != a || self.pai[b as usize] != b {
                continue;
            }
            // Entrada velha: a fronteira mudou depois de outra união.
            let Some(x) = self.adj[a as usize].get(&b) else { continue };
            if forca(x).to_bits() != f {
                continue;
            }
            let area = if so_melhor { self.area[a as usize] } else { self.area[a as usize].min(self.area[b as usize]) };
            if !pode(area, f32::from_bits(f)) {
                continue;
            }
            let (fica, sai) =
                if self.adj[a as usize].len() >= self.adj[b as usize].len() { (a, b) } else { (b, a) };
            self.pai[sai as usize] = fica;
            self.area[fica as usize] += self.area[sai as usize];
            let velhas = std::mem::take(&mut self.adj[sai as usize]);
            self.adj[fica as usize].remove(&sai);
            let mut mexidas = vec![];
            for (c, x) in velhas {
                if c == fica {
                    continue;
                }
                self.adj[c as usize].remove(&sai);
                let y = self.adj[fica as usize].entry(c).or_default();
                y.0 += x.0;
                y.1 += x.1;
                let y = *y;
                self.adj[c as usize].insert(fica, y);
                mexidas.push(c);
            }
            por(self, fica, &mut fila);
            if so_melhor {
                for c in mexidas {
                    por(self, c, &mut fila);
                }
            }
        }
    }
}

#[cfg(test)]
mod testes {
    use super::*;
    use crate::arquivos::testes::cubo;

    #[test]
    fn cubo_tem_seis_faces() {
        let m = cubo();
        let op = Opcoes { modo: Modo::Quinas, detalhe: 0.5, escala: 1.0, angulo: 30.0, area_min: 0.0 };
        assert_eq!(detectar(&m, &m.vizinhanca(), &op).1, 6);
    }

    #[test]
    fn recorte_igual_ao_inteiro() {
        let m = cubo();
        let viz = m.vizinhanca();
        let op = Opcoes { modo: Modo::Quinas, detalhe: 0.5, escala: 1.0, angulo: 30.0, area_min: 0.0 };
        let todos: Vec<u32> = (0..m.t.len() as u32).collect();
        assert_eq!(detectar_em(&m, &viz, &todos, &op, None), detectar(&m, &viz, &op));
        assert_eq!(detectar_em(&m, &viz, &todos[..4], &op, None).1, 2);
    }

    #[test]
    fn amendoim_tem_duas_partes() {
        // Esfera com uma cintura funda no meio.
        let mut m = crate::corte::testes::esfera(60, |_| 0).malha;
        for p in &mut m.v {
            let k = 1.0 - 0.5 * (-(p.z / 4.0).powi(2)).exp();
            p.x *= k;
            p.y *= k;
        }
        let op = Opcoes { modo: Modo::Vales, detalhe: 0.5, escala: 2.0, angulo: 30.0, area_min: 20.0 };
        let (parte, n) = detectar(&m, &m.vizinhanca(), &op);
        assert_eq!(n, 2);
        for (i, &p) in parte.iter().enumerate() {
            let z = m.centro_tri(i).z;
            if z.abs() > 3.0 {
                assert_eq!(p, parte[(0..m.t.len()).find(|&j| m.centro_tri(j).z * z > 60.0).unwrap()]);
            }
        }
    }
}
