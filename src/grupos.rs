//! Regiões da pintura prontas para mostrar: cada uma com seus triângulos em sequência,
//! as linhas do contorno, o centro e a área.

use crate::corte::{regioes, Peca, PELE, PINO};
use crate::malha::{pontas, Malha, NADA};
use glam::Vec3;
use rayon::prelude::*;

#[derive(Clone, Debug)]
pub struct Grupo {
    pub cor: u16,
    pub area: f32,
    pub centro: Vec3,
    /// Raio da esfera em volta do centro que contém a região.
    pub raio: f32,
    /// Faixa em `Grupos::ordem`.
    pub tris: std::ops::Range<u32>,
    /// Faixa em `Grupos::linhas`.
    pub linhas: std::ops::Range<u32>,
}

pub struct Grupos {
    pub g: Vec<Grupo>,
    /// Região de cada triângulo.
    pub reg: Vec<u32>,
    /// Triângulos em ordem de região.
    pub ordem: Vec<u32>,
    pub linhas: Vec<[u32; 2]>,
    /// Área de cada cor da paleta, em mm².
    pub area_cor: Vec<f32>,
}

pub fn agrupar(m: &Malha, rotulo: &[u16], viz: &[u32], cores: usize) -> Grupos {
    let (reg, n) = regioes(rotulo, viz);
    let mut conta = vec![0u32; n + 1];
    reg.iter().for_each(|&r| conta[r as usize + 1] += 1);
    for i in 0..n {
        conta[i + 1] += conta[i];
    }
    let mut pos = conta.clone();
    let mut ordem = vec![0u32; reg.len()];
    for (i, &r) in reg.iter().enumerate() {
        ordem[pos[r as usize] as usize] = i as u32;
        pos[r as usize] += 1;
    }
    // Cada região tem o seu próprio contorno, mesmo que a vizinha use a mesma aresta.
    let partes: Vec<(Grupo, Vec<[u32; 2]>)> = (0..n)
        .into_par_iter()
        .map(|r| {
            let faixa = conta[r]..conta[r + 1];
            let tris = &ordem[faixa.start as usize..faixa.end as usize];
            let (mut a, mut b, mut area) = (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY), 0.0);
            let mut linhas = vec![];
            for &t in tris {
                for p in m.tri(t as usize) {
                    a = a.min(p);
                    b = b.max(p);
                }
                area += m.area(t as usize);
                for h in t * 3..t * 3 + 3 {
                    let o = viz[h as usize];
                    if o == NADA || reg[o as usize / 3] != r as u32 {
                        let (p, q) = pontas(&m.t, h);
                        linhas.push([p, q]);
                    }
                }
            }
            let g = Grupo { cor: rotulo[tris[0] as usize], area, centro: (a + b) * 0.5, raio: (b - a).length() * 0.5, tris: faixa, linhas: 0..0 };
            (g, linhas)
        })
        .collect();
    let mut linhas = vec![];
    let mut area_cor = vec![0.0; cores];
    let g = partes
        .into_iter()
        .map(|(mut g, l)| {
            g.linhas = linhas.len() as u32..(linhas.len() + l.len()) as u32;
            linhas.extend(l);
            area_cor[g.cor as usize] += g.area;
            g
        })
        .collect();
    Grupos { g, reg, ordem, linhas, area_cor }
}

/// Linhas de uma peça pronta: onde a pele encontra o corte, e o contorno dos pinos.
pub fn linhas_da_peca(p: &Peca) -> Vec<[u32; 2]> {
    let viz = p.malha.vizinhanca();
    let tipo = |t: usize| match p.classe[t] {
        PELE => 0,
        PINO => 1,
        _ => 2,
    };
    (0..viz.len())
        .into_par_iter()
        .filter(|&h| {
            let o = viz[h];
            o == NADA || (h < o as usize && tipo(h / 3) != tipo(o as usize / 3))
        })
        .map(|h| {
            let (a, b) = pontas(&p.malha.t, h as u32);
            [a, b]
        })
        .collect()
}

#[cfg(test)]
mod testes {
    use super::*;
    use crate::corte::testes::esfera;

    #[test]
    fn faixas_cobrem_tudo() {
        let m = esfera(30, |p| if p.z > 10.0 || p.z < -10.0 { 1 } else { 0 });
        let viz = m.malha.vizinhanca();
        let g = agrupar(&m.malha, &m.rotulo, &viz, 2);
        assert_eq!(g.g.len(), 3);
        assert_eq!(g.g.iter().map(|x| x.tris.len()).sum::<usize>(), m.malha.t.len());
        for (r, x) in g.g.iter().enumerate() {
            assert!(g.ordem[x.tris.start as usize..x.tris.end as usize].iter().all(|&t| g.reg[t as usize] == r as u32));
            assert!(!x.linhas.is_empty());
        }
        // O cinto tem dois contornos: tantas linhas quanto as duas calotas juntas.
        let cinto = g.g.iter().find(|x| x.cor == 0).unwrap().linhas.len();
        assert_eq!(cinto * 2, g.linhas.len());
        let total: f32 = (0..m.malha.t.len()).map(|i| m.malha.area(i)).sum();
        assert!((g.area_cor.iter().sum::<f32>() - total).abs() < total * 1e-4);
    }
}
