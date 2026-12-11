//! Ajudas da pintura: leva a cor às dobras e ao outro lado das paredes finas, e junta as
//! partezinhas que sobram.

use crate::bvh::Bvh;
use crate::corte::{limpar_manchas, regioes};
use crate::malha::{pontas, Malha, NADA};
use glam::Vec3;
use rayon::prelude::*;
use rustc_hash::FxHashMap;

/// Ninguém de fora enxerga este triângulo?
fn escondido(m: &Malha, bvh: &Bvh, t: u32) -> bool {
    const RAIOS: usize = 32;
    let n = m.normal2(t as usize).normalize_or_zero();
    if n == Vec3::ZERO {
        return true;
    }
    let o = m.centro_tri(t as usize) + n * 0.01;
    let x = n.any_orthonormal_vector();
    let y = n.cross(x);
    (0..RAIOS).all(|k| {
        let z = 1.0 - (k as f32 + 0.5) / RAIOS as f32;
        let (s, c) = (k as f32 * 2.399_963).sin_cos();
        bvh.raio(m, o, n * z + (x * c + y * s) * (1.0 - z * z).sqrt(), 0.0, f32::INFINITY).is_some()
    })
}

/// Ponto do outro lado da parede, se ela tiver no máximo `parede` de espessura.
pub fn outro_lado(m: &Malha, bvh: &Bvh, t: u32, p: Vec3, parede: f32) -> Option<(u32, Vec3)> {
    let n = m.normal2(t as usize).try_normalize()?;
    let o = p - n * 0.005;
    let x = bvh.raio(m, o, -n, 0.0, parede)?;
    // Só vale se for mesmo uma parede: a outra face olha para o lado oposto.
    (m.normal2(x.tri as usize).normalize_or_zero().dot(n) < -0.5).then(|| (x.tri, o - n * x.t))
}

/// Depois de pintar, leva a cor da região de `semente` ao que ficou por dentro dela: dobras
/// que ninguém vê e, se `de` for dado, o verso das paredes finas que ainda tem a cor antiga.
/// Devolve quantas regiões mudaram.
pub fn completar(m: &Malha, viz: &[u32], bvh: &Bvh, rot: &mut [u16], semente: u32, de: Option<u16>, parede: f32) -> usize {
    let para = rot[semente as usize];
    let mut total = 0;
    for _ in 0..3 {
        let (reg, n) = regioes(rot, viz);
        let eu = reg[semente as usize];
        let mut tris: Vec<Vec<u32>> = vec![vec![]; n];
        for (i, &r) in reg.iter().enumerate() {
            tris[r as usize].push(i as u32);
        }
        // Quanto do contorno de cada vizinha encosta na região pintada.
        let mut toca: FxHashMap<u32, f32> = FxHashMap::default();
        for &t in &tris[eu as usize] {
            for h in t * 3..t * 3 + 3 {
                let o = viz[h as usize];
                if o != NADA && reg[o as usize / 3] != eu {
                    let (a, b) = pontas(&m.t, h);
                    *toca.entry(reg[o as usize / 3]).or_default() += m.v[a as usize].distance(m.v[b as usize]);
                }
            }
        }
        let grande = tris[eu as usize].len();
        let mudam: Vec<u32> = (0..n as u32)
            .into_par_iter()
            .filter(|&r| {
                let t = &tris[r as usize];
                let cor = rot[t[0] as usize];
                if r == eu || cor == para || t.len() > grande {
                    return false;
                }
                let verso = de == Some(cor);
                let Some(&comum) = toca.get(&r).or(verso.then_some(&0.0)) else { return false };
                let amostra: Vec<u32> = t.iter().step_by(t.len().div_ceil(40)).copied().collect();
                let conta = |f: &dyn Fn(u32) -> bool| amostra.iter().filter(|&&x| f(x)).count() as f32 / amostra.len() as f32;
                if comum > 0.0 {
                    let contorno: f32 = t
                        .iter()
                        .flat_map(|&t| t * 3..t * 3 + 3)
                        .filter(|&h| viz[h as usize] == NADA || reg[viz[h as usize] as usize / 3] != r)
                        .map(|h| {
                            let (a, b) = pontas(&m.t, h);
                            m.v[a as usize].distance(m.v[b as usize])
                        })
                        .sum();
                    if comum > contorno * 0.5 && conta(&|x| escondido(m, bvh, x)) >= 0.7 {
                        return true;
                    }
                }
                verso
                    && conta(&|x| {
                        outro_lado(m, bvh, x, m.centro_tri(x as usize), parede).is_some_and(|o| reg[o.0 as usize] == eu)
                    }) >= 0.7
            })
            .collect();
        if mudam.is_empty() {
            break;
        }
        total += mudam.len();
        for r in mudam {
            tris[r as usize].iter().for_each(|&t| rot[t as usize] = para);
        }
    }
    total
}

/// Cascas soltas menores que `area_min` ficam com a cor da superfície grande mais próxima.
pub fn prender_soltas(m: &Malha, viz: &[u32], bvh: &Bvh, rot: &mut [u16], area_min: f32) -> usize {
    let (casca, n) = regioes(&vec![0; rot.len()], viz);
    let mut area = vec![0.0f32; n];
    let mut um = vec![0u32; n];
    for (i, &r) in casca.iter().enumerate() {
        area[r as usize] += m.area(i);
        um[r as usize] = i as u32;
    }
    if area.iter().all(|&a| a < area_min) {
        return 0;
    }
    let nova: FxHashMap<u32, u16> = (0..n as u32)
        .into_par_iter()
        .filter(|&r| area[r as usize] < area_min)
        .filter_map(|r| {
            let p = m.centro_tri(um[r as usize] as usize);
            let x = bvh.perto_em(m, p, f32::INFINITY, |t| area[casca[t as usize] as usize] >= area_min)?;
            Some((r, rot[x.2 as usize]))
        })
        .collect();
    for (i, r) in casca.iter().enumerate() {
        if let Some(&c) = nova.get(r) {
            rot[i] = c;
        }
    }
    nova.len()
}

/// Junta tudo o que for menor que `area_min` à parte em volta (ou à mais próxima).
pub fn juntar_pequenas(m: &Malha, viz: &[u32], bvh: &Bvh, rot: &mut [u16], area_min: f32) -> usize {
    prender_soltas(m, viz, bvh, rot, area_min) + limpar_manchas(m, rot, viz, area_min)
}

#[cfg(test)]
mod testes {
    use super::*;
    use crate::corte::testes::esfera;

    /// Casca fina e aberta (uma cuia): por fora cor 1, por dentro cor 0.
    fn cuia() -> (Malha, Vec<u32>, Bvh, Vec<u16>) {
        let mut m = esfera(40, |_| 0).malha;
        let mut dentro = vec![false; m.v.len()];
        for (i, p) in m.v.iter_mut().enumerate() {
            // O lado de cima da esfera afunda e vira o interior da cuia.
            if p.z > 0.0 {
                let r = (p.x * p.x + p.y * p.y).sqrt() / 20.0;
                *p = Vec3::new(p.x * 0.93, p.y * 0.93, -(1.0 - r * r).max(0.0).sqrt() * 18.6);
                dentro[i] = true;
            }
        }
        let rot = m.t.iter().map(|t| !t.iter().any(|&k| dentro[k as usize]) as u16).collect();
        let (viz, b) = (m.vizinhanca(), Bvh::nova(&m));
        (m, viz, b, rot)
    }

    #[test]
    fn verso_da_parede_fina() {
        let (m, viz, b, antes) = cuia();
        let fora = antes.iter().position(|&r| r == 1).unwrap() as u32;
        // Sem saber a cor antiga, o interior é visível e fica como está.
        let mut r = antes.clone();
        assert_eq!(completar(&m, &viz, &b, &mut r, fora, None, 3.0), 0);
        // O interior tinha a mesma cor que acabou de ser trocada por fora: vai junto.
        assert_eq!(completar(&m, &viz, &b, &mut r, fora, Some(0), 3.0), 1);
        assert!(r.iter().all(|&x| x == 1));
        // Parede mais grossa que o limite: não mexe.
        let mut r = antes.clone();
        assert_eq!(completar(&m, &viz, &b, &mut r, fora, Some(0), 0.5), 0);
    }

    #[test]
    fn detalhe_visivel_nao_some() {
        let m = esfera(60, |p| (p.z > 19.5) as u16);
        let (viz, b) = (m.malha.vizinhanca(), Bvh::nova(&m.malha));
        let mut r = m.rotulo.clone();
        let t = r.iter().position(|&x| x == 0).unwrap() as u32;
        assert_eq!(completar(&m.malha, &viz, &b, &mut r, t, Some(2), 3.0), 0);
        assert_eq!(r, m.rotulo);
    }

    #[test]
    fn solta_pega_a_cor_mais_proxima() {
        let m = esfera(40, |p| (p.z > 0.0) as u16);
        let mut x = m.malha.clone();
        let mut r = m.rotulo.clone();
        let b = x.v.len() as u32;
        x.v.extend([Vec3::new(0.0, 0.0, 21.0), Vec3::new(0.1, 0.0, 21.0), Vec3::new(0.0, 0.1, 21.0)]);
        x.t.push([b, b + 1, b + 2]);
        r.push(7);
        let (viz, bv) = (x.vizinhanca(), Bvh::nova(&x));
        assert_eq!(juntar_pequenas(&x, &viz, &bv, &mut r, 5.0), 1);
        assert_eq!(*r.last().unwrap(), 1);
    }
}
