//! Suaviza a fronteira entre cores. A cor vira um peso por vértice, que se espalha pelos
//! vizinhos; depois os triângulos são cortados onde uma cor passa a pesar mais que a outra.
//! A linha nova atravessa triângulos, então não herda o serrilhado da malha.

use crate::corte::Csr;
use crate::malha::{pontas, Malha, Modelo, NADA};
use rayon::prelude::*;
use rustc_hash::FxHashMap;

type Pesos = Vec<(u16, f32)>;

fn somar(p: &mut Pesos, r: u16, x: f32) {
    match p.iter_mut().find(|k| k.0 == r) {
        Some(k) => k.1 += x,
        None => p.push((r, x)),
    }
}

fn peso(p: &Pesos, r: u16) -> f32 {
    p.iter().find(|k| k.0 == r).map_or(0.0, |k| k.1)
}

/// `voltas`: quanto suavizar (cada volta alcança mais um anel de vizinhos).
pub fn suavizar(m: &Modelo, viz: &[u32], voltas: usize) -> Modelo {
    let csr = Csr::novo(&m.malha);
    let n = m.malha.v.len();
    // Faixa de trabalho: vértices a até `voltas + 1` passos da fronteira.
    let mut local = vec![NADA; n];
    let mut faixa: Vec<u32> = vec![];
    for h in 0..viz.len() as u32 {
        let o = viz[h as usize];
        if o != NADA && m.rotulo[o as usize / 3] != m.rotulo[h as usize / 3] {
            let a = pontas(&m.malha.t, h).0;
            if local[a as usize] == NADA {
                local[a as usize] = faixa.len() as u32;
                faixa.push(a);
            }
        }
    }
    if faixa.is_empty() {
        return m.clone();
    }
    let mut ini = 0;
    for _ in 0..voltas + 1 {
        let fim = faixa.len();
        for i in ini..fim {
            for &k in csr.de(faixa[i] as usize) {
                if local[k as usize] == NADA {
                    local[k as usize] = faixa.len() as u32;
                    faixa.push(k);
                }
            }
        }
        ini = fim;
    }
    // Peso inicial: fração da área em volta do vértice. Fora da faixa, uma cor só.
    let mut unica = vec![0u16; n];
    let mut w: Vec<Pesos> = vec![vec![]; faixa.len()];
    for (i, t) in m.malha.t.iter().enumerate() {
        let a = m.malha.area(i).max(1e-9);
        for &k in t {
            unica[k as usize] = m.rotulo[i];
            if local[k as usize] != NADA {
                somar(&mut w[local[k as usize] as usize], m.rotulo[i], a);
            }
        }
    }
    w.par_iter_mut().for_each(|p| {
        let s: f32 = p.iter().map(|k| k.1).sum();
        p.iter_mut().for_each(|k| k.1 /= s);
    });
    for _ in 0..voltas {
        w = (0..faixa.len())
            .into_par_iter()
            .map(|i| {
                let v = csr.de(faixa[i] as usize);
                let mut p: Pesos = w[i].iter().map(|k| (k.0, k.1 * 0.5)).collect();
                let f = 0.5 / v.len() as f32;
                for &k in v {
                    match local[k as usize] {
                        NADA => somar(&mut p, unica[k as usize], f),
                        l => w[l as usize].iter().for_each(|x| somar(&mut p, x.0, x.1 * f)),
                    }
                }
                p
            })
            .collect();
    }
    // Cor vencedora de cada vértice (empate: o menor número, para ser sempre igual).
    let vence: Vec<u16> = w
        .par_iter()
        .map(|p| p.iter().copied().reduce(|a, b| if b.1 > a.1 || (b.1 == a.1 && b.0 < a.0) { b } else { a }).unwrap().0)
        .collect();
    let cor = |k: u32| match local[k as usize] {
        NADA => unica[k as usize],
        l => vence[l as usize],
    };

    let mut s = Modelo {
        malha: Malha { v: m.malha.v.clone(), t: Vec::with_capacity(m.malha.t.len()) },
        rotulo: Vec::with_capacity(m.rotulo.len()),
        paleta: m.paleta.clone(),
    };
    let mut cortes: FxHashMap<(u32, u32), u32> = FxHashMap::default();
    let mut cortar = |v: &mut Vec<glam::Vec3>, a: u32, b: u32| {
        let (a, b) = (a.min(b), a.max(b));
        *cortes.entry((a, b)).or_insert_with(|| {
            let (ca, cb) = (cor(a), cor(b));
            let d = |k: u32| match local[k as usize] {
                NADA if unica[k as usize] == ca => 1.0,
                NADA => -1.0,
                l => peso(&w[l as usize], ca) - peso(&w[l as usize], cb),
            };
            let (x, y) = (d(a), d(b));
            // Longe das pontas, para não criar triângulos em agulha.
            let f = if x - y > 1e-9 { (x / (x - y)).clamp(0.1, 0.9) } else { 0.5 };
            v.push(v[a as usize].lerp(v[b as usize], f));
            v.len() as u32 - 1
        })
    };
    for t in &m.malha.t {
        let c = t.map(cor);
        let mut por = |t: [u32; 3], r: u16| {
            s.malha.t.push(t);
            s.rotulo.push(r);
        };
        if c[0] == c[1] && c[1] == c[2] {
            por(*t, c[0]);
            continue;
        }
        if c[0] != c[1] && c[1] != c[2] && c[0] != c[2] {
            let x = cortar(&mut s.malha.v, t[0], t[1]);
            let y = cortar(&mut s.malha.v, t[1], t[2]);
            let z = cortar(&mut s.malha.v, t[2], t[0]);
            let meio = t.iter().map(|&k| m.malha.v[k as usize]).sum::<glam::Vec3>() / 3.0;
            s.malha.v.push(meio);
            let o = s.malha.v.len() as u32 - 1;
            por([t[0], x, o], c[0]);
            por([t[0], o, z], c[0]);
            por([t[1], y, o], c[1]);
            por([t[1], o, x], c[1]);
            por([t[2], z, o], c[2]);
            por([t[2], o, y], c[2]);
            continue;
        }
        // Um vértice sozinho contra dois.
        let k = (0..3).find(|&k| c[k] != c[(k + 1) % 3] && c[k] != c[(k + 2) % 3]).unwrap();
        let (a, b, d) = (t[k], t[(k + 1) % 3], t[(k + 2) % 3]);
        let x = cortar(&mut s.malha.v, a, b);
        let y = cortar(&mut s.malha.v, d, a);
        por([a, x, y], c[k]);
        por([x, b, d], c[(k + 1) % 3]);
        por([x, d, y], c[(k + 1) % 3]);
    }
    s.malha.compactar();
    s
}

#[cfg(test)]
mod testes {
    use super::*;
    use crate::corte::testes::esfera;

    fn fronteira(m: &Modelo) -> f32 {
        let viz = m.malha.vizinhanca();
        (0..viz.len() as u32)
            .filter(|&h| m.rotulo[viz[h as usize] as usize / 3] != m.rotulo[h as usize / 3])
            .map(|h| pontas(&m.malha.t, h))
            .map(|(a, b)| m.malha.v[a as usize].distance(m.malha.v[b as usize]))
            .sum::<f32>()
            / 2.0
    }

    #[test]
    fn linha_serrilhada_fica_lisa() {
        // Plano inclinado em relação à grade: fronteira em dentes.
        let m = esfera(60, |p| (p.z + 0.37 * p.x + 0.21 * p.y > 0.0) as u16);
        let s = suavizar(&m, &m.malha.vizinhanca(), 6);
        assert_eq!(s.malha.arestas_abertas(), 0);
        assert!((s.malha.volume() / m.malha.volume() - 1.0).abs() < 1e-5);
        let ideal = std::f32::consts::TAU * 20.0;
        let (antes, depois) = (fronteira(&m), fronteira(&s));
        assert!(antes > ideal * 1.1, "antes {antes} ideal {ideal}");
        assert!(depois < ideal * 1.03, "depois {depois} ideal {ideal}");
    }

    #[test]
    fn tres_cores_continuam_fechadas() {
        let m = esfera(40, |p| if p.z > 0.0 { 0 } else if p.x > 0.0 { 1 } else { 2 });
        let s = suavizar(&m, &m.malha.vizinhanca(), 4);
        assert_eq!(s.malha.arestas_abertas(), 0);
        assert!(s.areas().iter().all(|a| *a > 500.0));
    }
}
