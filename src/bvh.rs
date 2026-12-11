//! Árvore de caixas para lançar raios: clique no modelo e medida de espessura.

use crate::malha::Malha;
use glam::Vec3;
use rayon::prelude::*;

struct No {
    min: Vec3,
    max: Vec3,
    /// Folha (n > 0): início em `ordem`. Nó interno: filho direito (o esquerdo é o seguinte).
    a: u32,
    n: u32,
}

pub struct Bvh {
    nos: Vec<No>,
    ordem: Vec<u32>,
}

#[derive(Clone, Copy, Debug)]
pub struct Toque {
    pub t: f32,
    pub tri: u32,
}

impl Bvh {
    pub fn nova(m: &Malha) -> Self {
        let caixas: Vec<(Vec3, Vec3, Vec3)> = (0..m.t.len())
            .into_par_iter()
            .map(|i| {
                let [a, b, c] = m.tri(i);
                let (mi, ma) = (a.min(b).min(c), a.max(b).max(c));
                (mi, ma, (mi + ma) * 0.5)
            })
            .collect();
        let mut ordem: Vec<u32> = (0..m.t.len() as u32).collect();
        let mut nos = Vec::with_capacity(m.t.len() / 2 + 1);
        if !ordem.is_empty() {
            Self::montar(&caixas, &mut ordem, 0, &mut nos);
        }
        Bvh { nos, ordem }
    }

    fn montar(cx: &[(Vec3, Vec3, Vec3)], ordem: &mut [u32], base: u32, nos: &mut Vec<No>) {
        let (mut mi, mut ma) = (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY));
        let (mut cmi, mut cma) = (mi, ma);
        for &i in ordem.iter() {
            let c = &cx[i as usize];
            mi = mi.min(c.0);
            ma = ma.max(c.1);
            cmi = cmi.min(c.2);
            cma = cma.max(c.2);
        }
        let eu = nos.len();
        nos.push(No { min: mi, max: ma, a: base, n: ordem.len() as u32 });
        let d = cma - cmi;
        if ordem.len() <= 6 {
            return;
        }
        let eixo = if d.x >= d.y && d.x >= d.z {
            0
        } else if d.y >= d.z {
            1
        } else {
            2
        };
        let meio = ordem.len() / 2;
        ordem.select_nth_unstable_by(meio, |&a, &b| cx[a as usize].2[eixo].total_cmp(&cx[b as usize].2[eixo]));
        let (e, r) = ordem.split_at_mut(meio);
        Self::montar(cx, e, base, nos);
        let dir = nos.len() as u32;
        Self::montar(cx, r, base + meio as u32, nos);
        nos[eu].a = dir;
        nos[eu].n = 0;
    }

    /// Primeiro triângulo atingido entre `tmin` e `tmax`.
    pub fn raio(&self, m: &Malha, o: Vec3, d: Vec3, tmin: f32, tmax: f32) -> Option<Toque> {
        self.raio_em(m, o, d, tmin, tmax, |_| true)
    }

    /// Como `raio`, só nos triângulos que `vale` aceitar.
    pub fn raio_em(&self, m: &Malha, o: Vec3, d: Vec3, tmin: f32, tmax: f32, vale: impl Fn(u32) -> bool) -> Option<Toque> {
        let mut melhor: Option<Toque> = None;
        self.percorrer(m, o, d, tmin, tmax, |t, tri| {
            if vale(tri) {
                melhor = Some(Toque { t, tri });
            }
            melhor.map_or(tmax, |x| x.t)
        });
        melhor
    }

    /// O ponto está dentro da malha? (paridade de cruzamentos, por maioria)
    pub fn dentro(&self, m: &Malha, p: Vec3) -> bool {
        // Direções sem simetria, para fugir de arestas e vértices.
        const DIRS: [Vec3; 3] = [
            Vec3::new(0.577_31, 0.211_47, 0.788_69),
            Vec3::new(-0.682_13, 0.501_77, 0.532_01),
            Vec3::new(0.130_93, -0.871_29, 0.472_99),
        ];
        let sim = DIRS.iter().filter(|&&d| {
            let mut n = 0;
            self.percorrer(m, p, d, 0.0, f32::INFINITY, |_, _| {
                n += 1;
                f32::INFINITY
            });
            n % 2 == 1
        });
        sim.count() >= 2
    }

    /// Ponto da malha mais perto de `p`, se houver algum a menos de `max`.
    pub fn perto(&self, m: &Malha, p: Vec3, max: f32) -> Option<(f32, Vec3)> {
        self.perto_em(m, p, max, |_| true).map(|x| (x.0, x.1))
    }

    /// Como `perto`, só nos triângulos que `vale` aceitar; devolve também o triângulo.
    pub fn perto_em(&self, m: &Malha, p: Vec3, max: f32, vale: impl Fn(u32) -> bool) -> Option<(f32, Vec3, u32)> {
        if self.nos.is_empty() {
            return None;
        }
        let dist = |n: &No| (n.min - p).max(p - n.max).max(Vec3::ZERO).length_squared();
        let mut melhor = (max * max, None);
        let mut pilha = [(0.0f32, 0u32); 64];
        let mut topo = 1;
        while topo > 0 {
            topo -= 1;
            let (d, i) = pilha[topo];
            if d >= melhor.0 {
                continue;
            }
            let no = &self.nos[i as usize];
            if no.n > 0 {
                for &k in &self.ordem[no.a as usize..(no.a + no.n) as usize] {
                    let q = no_triangulo(p, m.tri(k as usize));
                    let d = q.distance_squared(p);
                    if d < melhor.0 && vale(k) {
                        melhor = (d, Some((q, k)));
                    }
                }
                continue;
            }
            let (a, b) = (i + 1, no.a);
            let (da, db) = (dist(&self.nos[a as usize]), dist(&self.nos[b as usize]));
            // O mais perto fica no topo da pilha.
            let ordem = if da < db { [(db, b), (da, a)] } else { [(da, a), (db, b)] };
            pilha[topo..topo + 2].copy_from_slice(&ordem);
            topo += 2;
        }
        melhor.1.map(|(q, k)| (melhor.0.sqrt(), q, k))
    }

    fn percorrer(&self, m: &Malha, o: Vec3, d: Vec3, tmin: f32, mut tmax: f32, mut f: impl FnMut(f32, u32) -> f32) {
        if self.nos.is_empty() {
            return;
        }
        let inv = d.recip();
        let mut pilha = [0u32; 64];
        let mut topo = 1;
        while topo > 0 {
            topo -= 1;
            let i = pilha[topo] as usize;
            let no = &self.nos[i];
            let (a, b) = ((no.min - o) * inv, (no.max - o) * inv);
            let entra = a.min(b).max_element().max(tmin);
            let sai = a.max(b).min_element().min(tmax);
            if entra > sai {
                continue;
            }
            if no.n == 0 {
                pilha[topo] = no.a;
                pilha[topo + 1] = i as u32 + 1;
                topo += 2;
                continue;
            }
            for &k in &self.ordem[no.a as usize..(no.a + no.n) as usize] {
                let [p, q, r] = m.tri(k as usize);
                let (e1, e2) = (q - p, r - p);
                let h = d.cross(e2);
                let det = e1.dot(h);
                if det.abs() < 1e-12 {
                    continue;
                }
                let s = o - p;
                let u = s.dot(h) / det;
                let w = s.cross(e1);
                let v = d.dot(w) / det;
                let t = e2.dot(w) / det;
                if u >= 0.0 && v >= 0.0 && u + v <= 1.0 && t > tmin && t < tmax {
                    tmax = f(t, k);
                }
            }
        }
    }
}

/// Ponto do triângulo mais perto de `p`.
fn no_triangulo(p: Vec3, [a, b, c]: [Vec3; 3]) -> Vec3 {
    let (ab, ac, ap) = (b - a, c - a, p - a);
    let (d1, d2) = (ab.dot(ap), ac.dot(ap));
    if d1 <= 0.0 && d2 <= 0.0 {
        return a;
    }
    let bp = p - b;
    let (d3, d4) = (ab.dot(bp), ac.dot(bp));
    if d3 >= 0.0 && d4 <= d3 {
        return b;
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        return a + ab * (d1 / (d1 - d3));
    }
    let cp = p - c;
    let (d5, d6) = (ab.dot(cp), ac.dot(cp));
    if d6 >= 0.0 && d5 <= d6 {
        return c;
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        return a + ac * (d2 / (d2 - d6));
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && d4 - d3 >= 0.0 && d5 - d6 >= 0.0 {
        return b + (c - b) * ((d4 - d3) / ((d4 - d3) + (d5 - d6)));
    }
    let k = 1.0 / (va + vb + vc);
    a + ab * (vb * k) + ac * (vc * k)
}
