//! Malha de triângulos com um rótulo (cor/região) por triângulo.

use glam::{DVec3, Vec3};
use rayon::prelude::*;
use rustc_hash::FxHashMap;

pub const NADA: u32 = u32::MAX;

#[derive(Clone, Debug, PartialEq)]
pub struct Cor {
    pub nome: String,
    pub rgb: [u8; 3],
}

#[derive(Clone, Default, Debug)]
pub struct Malha {
    pub v: Vec<Vec3>,
    pub t: Vec<[u32; 3]>,
}

/// Modelo aberto: a malha, o rótulo de cada triângulo e a cor de cada rótulo.
#[derive(Clone, Default, Debug)]
pub struct Modelo {
    pub malha: Malha,
    pub rotulo: Vec<u16>,
    pub paleta: Vec<Cor>,
}

/// Cores distintas e legíveis para regiões criadas pelo programa.
pub fn cor_automatica(i: usize) -> [u8; 3] {
    const BASE: [[u8; 3]; 12] = [
        [214, 208, 196],
        [226, 109, 72],
        [64, 140, 166],
        [238, 186, 76],
        [120, 162, 92],
        [152, 108, 168],
        [204, 92, 122],
        [84, 104, 148],
        [176, 132, 92],
        [92, 176, 160],
        [232, 152, 160],
        [128, 128, 136],
    ];
    if i < BASE.len() {
        return BASE[i];
    }
    let h = (i as f32 * 0.618_034).fract() * 6.0;
    let s = 0.45 + 0.1 * (i % 3) as f32;
    let v = 0.62 + 0.09 * (i % 4) as f32;
    let f = |n: f32| {
        let k = (n + h) % 6.0;
        ((v - v * s * k.min(4.0 - k).clamp(0.0, 1.0)) * 255.0) as u8
    };
    [f(5.0), f(3.0), f(1.0)]
}

impl Malha {
    pub fn tri(&self, i: usize) -> [Vec3; 3] {
        self.t[i].map(|k| self.v[k as usize])
    }

    /// Normal não normalizada (comprimento = 2 × área).
    pub fn normal2(&self, i: usize) -> Vec3 {
        let [a, b, c] = self.tri(i);
        (b - a).cross(c - a)
    }

    pub fn area(&self, i: usize) -> f32 {
        self.normal2(i).length() * 0.5
    }

    pub fn centro_tri(&self, i: usize) -> Vec3 {
        let [a, b, c] = self.tri(i);
        (a + b + c) / 3.0
    }

    pub fn limites(&self) -> (Vec3, Vec3) {
        if self.v.is_empty() {
            return (Vec3::ZERO, Vec3::ZERO);
        }
        self.v.par_iter().map(|&p| (p, p)).reduce(
            || (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY)),
            |a, b| (a.0.min(b.0), a.1.max(b.1)),
        )
    }

    pub fn volume(&self) -> f64 {
        let o = self.v.first().copied().unwrap_or(Vec3::ZERO).as_dvec3();
        self.t
            .par_iter()
            .map(|t| {
                let [a, b, c]: [DVec3; 3] = t.map(|k| self.v[k as usize].as_dvec3() - o);
                a.dot(b.cross(c)) / 6.0
            })
            .sum()
    }

    /// Normais por vértice, ponderadas pela área.
    pub fn normais_vertices(&self) -> Vec<Vec3> {
        let mut n = vec![Vec3::ZERO; self.v.len()];
        for (i, t) in self.t.iter().enumerate() {
            let k = self.normal2(i);
            for &a in t {
                n[a as usize] += k;
            }
        }
        n.par_iter_mut().for_each(|x| *x = x.normalize_or_zero());
        n
    }

    /// Junta vértices na mesma posição e remove triângulos que viraram linha.
    /// Devolve os índices dos triângulos que ficaram.
    pub fn soldar(&mut self) -> Vec<u32> {
        let mut mapa: FxHashMap<[u32; 3], u32> = FxHashMap::default();
        mapa.reserve(self.v.len() / 4);
        let mut novos = Vec::with_capacity(self.v.len() / 4);
        let troca: Vec<u32> = self
            .v
            .iter()
            .map(|&p| {
                let q = p + Vec3::ZERO; // -0.0 vira 0.0
                *mapa.entry(q.to_array().map(f32::to_bits)).or_insert_with(|| {
                    novos.push(q);
                    novos.len() as u32 - 1
                })
            })
            .collect();
        self.v = novos;
        let mut ficaram = Vec::with_capacity(self.t.len());
        let mut t2 = Vec::with_capacity(self.t.len());
        for (i, t) in self.t.iter().enumerate() {
            let t = t.map(|k| troca[k as usize]);
            if t[0] != t[1] && t[1] != t[2] && t[0] != t[2] {
                t2.push(t);
                ficaram.push(i as u32);
            }
        }
        self.t = t2;
        ficaram
    }

    /// Remove vértices que nenhum triângulo usa.
    pub fn compactar(&mut self) {
        let mut troca = vec![NADA; self.v.len()];
        let mut v = Vec::new();
        for t in &mut self.t {
            for k in t {
                let r = &mut troca[*k as usize];
                if *r == NADA {
                    *r = v.len() as u32;
                    v.push(self.v[*k as usize]);
                }
                *k = *r;
            }
        }
        self.v = v;
    }

    /// Vizinhança por meia-aresta. A meia-aresta `3*t + i` vai do vértice `i` ao `i+1`
    /// do triângulo `t`; o valor é a meia-aresta oposta, ou `NADA` em borda aberta.
    pub fn vizinhanca(&self) -> Vec<u32> {
        let mut ar: Vec<(u64, u32)> = self
            .t
            .par_iter()
            .enumerate()
            .flat_map_iter(|(i, t)| {
                let t = *t;
                (0..3).map(move |k| {
                    let (a, b) = (t[k], t[(k + 1) % 3]);
                    (((a.min(b) as u64) << 32) | a.max(b) as u64, (i * 3 + k) as u32)
                })
            })
            .collect();
        ar.par_sort_unstable();
        let mut viz = vec![NADA; self.t.len() * 3];
        let sobe = |h: u32| {
            let (a, b) = pontas(&self.t, h);
            a < b
        };
        let mut i = 0;
        while i < ar.len() {
            let mut j = i + 1;
            while j < ar.len() && ar[j].0 == ar[i].0 {
                j += 1;
            }
            // Caso comum: exatamente duas, opostas. Arestas com mais faces são
            // emparelhadas em ordem, sempre sentido contra sentido.
            for a in i..j {
                let ha = ar[a].1;
                if viz[ha as usize] != NADA {
                    continue;
                }
                for x in &ar[a + 1..j] {
                    if viz[x.1 as usize] == NADA && sobe(ha) != sobe(x.1) {
                        viz[ha as usize] = x.1;
                        viz[x.1 as usize] = ha;
                        break;
                    }
                }
            }
            i = j;
        }
        viz
    }

    /// Quantas arestas orientadas não têm par. Zero = malha fechada.
    pub fn arestas_abertas(&self) -> usize {
        self.vizinhanca().iter().filter(|&&h| h == NADA).count()
    }
}

/// Origem e destino de uma meia-aresta.
#[inline]
pub fn pontas(t: &[[u32; 3]], h: u32) -> (u32, u32) {
    let k = t[h as usize / 3];
    (k[h as usize % 3], k[(h as usize + 1) % 3])
}

impl Modelo {
    pub fn novo(malha: Malha) -> Self {
        let n = malha.t.len();
        Modelo {
            malha,
            rotulo: vec![0; n],
            paleta: vec![Cor { nome: "Corpo".into(), rgb: cor_automatica(0) }],
        }
    }

    /// Área em mm² de cada rótulo.
    pub fn areas(&self) -> Vec<f64> {
        let mut a = vec![0.0; self.paleta.len()];
        for (i, &r) in self.rotulo.iter().enumerate() {
            a[r as usize] += self.malha.area(i) as f64;
        }
        a
    }
}
