//! Corte de peças fechadas por um plano. Os dois lados saem fechados com a mesma superfície.

use crate::bvh::Bvh;
use crate::corte::{regioes, Peca, PELE};
use crate::malha::{Malha, NADA};
use crate::tampa::{pelicula, triangular};
use glam::{DVec2, Vec3};
use rustc_hash::FxHashMap;

/// Pontos `p` com `n · p = d`. O lado de cima é o da normal.
#[derive(Clone, Copy, Debug)]
pub struct Plano {
    pub n: Vec3,
    pub d: f32,
}

/// Distância mínima de um vértice ao plano; os mais próximos são afastados até aqui.
const MARGEM: f64 = 0.002;
/// Lascas com menos volume que isto (mm³) são descartadas.
const LASCA: f64 = 0.5;

/// Corta a peça. Cada pedaço solto vira uma peça. `None` se o plano não passa por ela.
pub fn cortar(peca: &Peca, pl: &Plano, corte: u32) -> Option<Vec<Peca>> {
    let n = pl.n.as_dvec3().normalize();
    let d = pl.d as f64;
    let mut v = peca.malha.v.clone();
    let s: Vec<f64> = v
        .iter_mut()
        .map(|p| {
            let s = n.dot(p.as_dvec3()) - d;
            if s.abs() >= MARGEM {
                return s;
            }
            let novo = if s >= 0.0 { MARGEM } else { -MARGEM };
            *p = (p.as_dvec3() + n * (novo - s)).as_vec3();
            novo
        })
        .collect();
    if s.iter().all(|&x| x > 0.0) || s.iter().all(|&x| x < 0.0) {
        return None;
    }

    // Triângulos de cada lado; os que cruzam o plano são repartidos.
    let mut lados: [(Vec<[u32; 3]>, Vec<u32>); 2] = Default::default();
    let mut novos: FxHashMap<(u32, u32), u32> = FxHashMap::default();
    let mut arestas: FxHashMap<u32, Vec<u32>> = FxHashMap::default();
    for (f, &c) in peca.malha.t.iter().zip(&peca.classe) {
        let cima = f.map(|k| s[k as usize] > 0.0);
        let k = match cima {
            [true, true, true] | [false, false, false] => {
                let l = &mut lados[cima[0] as usize];
                l.0.push(*f);
                l.1.push(c);
                continue;
            }
            _ => (0..3).find(|&k| cima[k] != cima[(k + 1) % 3] && cima[k] != cima[(k + 2) % 3]).unwrap(),
        };
        let mut meio = |a: u32, b: u32| {
            let (a, b) = (a.min(b), a.max(b));
            *novos.entry((a, b)).or_insert_with(|| {
                let (sa, sb) = (s[a as usize], s[b as usize]);
                let (pa, pb) = (v[a as usize].as_dvec3(), v[b as usize].as_dvec3());
                v.push(pa.lerp(pb, sa / (sa - sb)).as_vec3());
                v.len() as u32 - 1
            })
        };
        let (a, b, e) = (f[k], f[(k + 1) % 3], f[(k + 2) % 3]);
        let (x, y) = (meio(a, b), meio(a, e));
        let so = &mut lados[cima[k] as usize];
        so.0.push([a, x, y]);
        so.1.push(c);
        let par = &mut lados[!cima[k] as usize];
        par.0.extend([[x, b, e], [x, e, y]]);
        par.1.extend([c, c]);
        // Sentido da seção como aparece no lado de cima.
        let (p, q) = if cima[k] { (x, y) } else { (y, x) };
        arestas.entry(p).or_default().push(q);
    }

    // Tampas: com a normal do plano fecham o lado de baixo; viradas, o de cima.
    let lacos = encadear(arestas);
    let tampa = tampar(&mut v, &lacos, n.as_vec3());
    lados[0].0.extend(&tampa);
    lados[1].0.extend(tampa.iter().map(|t| [t[0], t[2], t[1]]));
    let mut saida = vec![];
    for (t, mut classe) in lados {
        classe.resize(t.len(), corte);
        saida.extend(separar(&v, t, classe).into_iter().map(|(malha, classe)| {
            let mut p = Peca { malha, classe, ..peca_vazia(peca) };
            p.medir();
            p
        }));
    }
    Some(saida)
}

fn peca_vazia(p: &Peca) -> Peca {
    Peca { nome: p.nome.clone(), cor: p.cor, malha: Malha::default(), classe: vec![], pino: p.pino, area: 0.0, volume: 0.0, metodo: p.metodo, abertas: 0 }
}

/// Liga as arestas da seção em contornos sem vértice repetido.
fn encadear(mut seg: FxHashMap<u32, Vec<u32>>) -> Vec<Vec<u32>> {
    let mut lacos = vec![];
    let mut inicios: Vec<u32> = seg.keys().copied().collect();
    inicios.sort_unstable();
    for ini in inicios {
        while seg.get(&ini).is_some_and(|s| !s.is_empty()) {
            let mut caminho = vec![ini];
            let mut onde: FxHashMap<u32, usize> = FxHashMap::from_iter([(ini, 0)]);
            let mut a = ini;
            while let Some(b) = seg.get_mut(&a).and_then(Vec::pop) {
                if let Some(&i) = onde.get(&b) {
                    let laco = caminho.split_off(i);
                    laco.iter().for_each(|k| {
                        onde.remove(k);
                    });
                    lacos.push(laco);
                }
                onde.insert(b, caminho.len());
                caminho.push(b);
                a = b;
            }
            // Peça que já estava aberta: fecha o que sobrou do caminho.
            if caminho.len() > 2 {
                lacos.push(caminho);
            }
        }
    }
    lacos.retain(|l| l.len() > 2);
    lacos
}

fn dentro(p: DVec2, poli: &[DVec2]) -> bool {
    let mut d = false;
    for i in 0..poli.len() {
        let (a, b) = (poli[i], poli[(i + 1) % poli.len()]);
        if (a.y > p.y) != (b.y > p.y) && p.x < (b.x - a.x) * (p.y - a.y) / (b.y - a.y) + a.x {
            d = !d;
        }
    }
    d
}

/// Fecha os contornos no plano, respeitando furos. Os triângulos olham para `n`.
fn tampar(v: &mut Vec<Vec3>, lacos: &[Vec<u32>], n: Vec3) -> Vec<[u32; 3]> {
    let Some(&k0) = lacos.first().and_then(|l| l.first()) else { return vec![] };
    let o = v[k0 as usize].as_dvec3();
    let x = n.as_dvec3().any_orthonormal_vector();
    let y = n.as_dvec3().cross(x);
    let no_plano: Vec<Vec<DVec2>> = lacos
        .iter()
        .map(|l| {
            let q = |k: &u32| v[*k as usize].as_dvec3() - o;
            l.iter().map(|k| DVec2::new(q(k).dot(x), q(k).dot(y))).collect()
        })
        .collect();
    let area: Vec<f64> =
        no_plano.iter().map(|l| (0..l.len()).map(|i| l[i].perp_dot(l[(i + 1) % l.len()])).sum::<f64>() * 0.5).collect();
    // Cada furo vai com o menor contorno externo que o contém.
    let mut grupos: Vec<Vec<usize>> = vec![];
    let mut grupo_de = vec![usize::MAX; lacos.len()];
    for i in 0..lacos.len() {
        if area[i] > 0.0 {
            grupo_de[i] = grupos.len();
            grupos.push(vec![i]);
        }
    }
    for i in 0..lacos.len() {
        if area[i] <= 0.0 {
            let pai = (0..lacos.len())
                .filter(|&j| area[j] > -area[i] && dentro(no_plano[i][0], &no_plano[j]))
                .min_by(|&a, &b| area[a].total_cmp(&area[b]));
            match pai {
                Some(j) => grupos[grupo_de[j]].push(i),
                None => grupos.push(vec![i]),
            }
        }
    }
    let mut saida = vec![];
    for g in grupos {
        let pts: Vec<DVec2> = g.iter().flat_map(|&i| no_plano[i].iter().copied()).collect();
        let ids: Vec<u32> = g.iter().flat_map(|&i| lacos[i].iter().copied()).collect();
        let tam: Vec<usize> = g.iter().map(|&i| lacos[i].len()).collect();
        let comp: Vec<f64> = g
            .iter()
            .flat_map(|&i| (0..no_plano[i].len()).map(move |k| (i, k)))
            .map(|(i, k)| no_plano[i][k].distance(no_plano[i][(k + 1) % no_plano[i].len()]))
            .collect();
        let pronto = (area[g[0]] > 0.0).then(|| triangular(&pts, &tam, &comp, Some(2500.0))).flatten();
        if let Some((p, t)) = pronto {
            let (k, b) = (ids.len(), v.len());
            v.extend(p[k..].iter().map(|q| (o + x * q.x + y * q.y).as_vec3()));
            saida.extend(t.iter().map(|f| f.map(|i| if (i as usize) < k { ids[i as usize] } else { (b + i as usize - k) as u32 })));
            continue;
        }
        // Seção que se cruza (a peça atravessa ela mesma ali): fecha contorno por contorno.
        for &i in &g {
            let c: Vec<Vec3> = lacos[i].iter().map(|&k| v[k as usize]).collect();
            let tampa = pelicula(&c);
            let (k, b) = (c.len() as u32, v.len() as u32);
            v.extend(&tampa.novos);
            saida.extend(tampa.t.iter().map(|f| f.map(|j| if j < k { lacos[i][j as usize] } else { b + j - k })));
        }
    }
    saida
}

/// Separa os pedaços que não se tocam. Cavidades ficam com o pedaço que as contém.
fn separar(v: &[Vec3], t: Vec<[u32; 3]>, classe: Vec<u32>) -> Vec<(Malha, Vec<u32>)> {
    let inteira = Malha { v: v.to_vec(), t };
    let viz = inteira.vizinhanca();
    let (reg, k) = regioes(&vec![0; inteira.t.len()], &viz);
    let mut partes: Vec<(Malha, Vec<u32>)> = vec![Default::default(); k];
    let mut troca = vec![(NADA, 0u32); inteira.v.len()];
    for (i, f) in inteira.t.iter().enumerate() {
        let p = &mut partes[reg[i] as usize];
        let f = f.map(|a| {
            let x = &mut troca[a as usize];
            // Vértice compartilhado por dois pedaços é copiado para cada um.
            if x.0 != reg[i] {
                *x = (reg[i], p.0.v.len() as u32);
                p.0.v.push(inteira.v[a as usize]);
            }
            x.1
        });
        p.0.t.push(f);
        p.1.push(classe[i]);
    }
    let mut vols: Vec<f64> = partes.iter().map(|p| p.0.volume()).collect();
    let cavidades: Vec<usize> = (0..k).filter(|&i| vols[i] < 0.0).collect();
    if !cavidades.is_empty() {
        let cheias: Vec<(usize, Bvh)> = (0..k).filter(|&i| vols[i] > LASCA).map(|i| (i, Bvh::nova(&partes[i].0))).collect();
        for i in cavidades {
            let p = partes[i].0.v[0];
            let pai = cheias.iter().filter(|(j, b)| b.dentro(&partes[*j].0, p)).min_by(|a, b| vols[a.0].total_cmp(&vols[b.0])).map(|x| x.0);
            if let Some(j) = pai {
                let (m, c) = std::mem::take(&mut partes[i]);
                let b = partes[j].0.v.len() as u32;
                partes[j].0.v.extend(m.v);
                partes[j].0.t.extend(m.t.iter().map(|f| f.map(|k| k + b)));
                partes[j].1.extend(c);
            }
            vols[i] = 0.0;
        }
    }
    let mut vi = vols.into_iter();
    partes.retain(|_| vi.next().unwrap() > LASCA);
    partes
}

/// A peça inteira, sem dividir por cor: ponto de partida para cortar um modelo sem pintura.
pub fn peca_inteira(malha: Malha, cor: u16) -> Peca {
    let classe = vec![PELE; malha.t.len()];
    let mut p = Peca { nome: String::new(), cor, malha, classe, pino: false, area: 0.0, volume: 0.0, metodo: crate::corte::Metodo::Auto, abertas: 0 };
    p.medir();
    p
}

#[cfg(test)]
mod testes {
    use super::*;
    use crate::corte::testes::esfera;

    fn conferir(p: &[Peca], total: f64) {
        for x in p {
            assert_eq!(x.abertas, 0);
            assert!(x.volume > 0.0);
            assert_eq!(x.classe.len(), x.malha.t.len());
        }
        let soma: f64 = p.iter().map(|x| x.volume).sum();
        assert!((soma - total).abs() < total * 1e-3, "{soma} x {total}");
    }

    #[test]
    fn esfera_ao_meio() {
        let p = peca_inteira(esfera(40, |_| 0).malha, 0);
        // O plano z = 0 passa exatamente por vértices da esfera.
        for (n, d) in [(Vec3::Z, 0.0), (Vec3::new(0.3, -0.5, 0.8), 4.0), (Vec3::X, 19.9)] {
            let q = cortar(&p, &Plano { n: n.normalize(), d }, 1).unwrap();
            assert_eq!(q.len(), 2);
            conferir(&q, p.volume);
            let corte = |x: &Peca| x.classe.iter().filter(|&&c| c == 1).count();
            assert_eq!(corte(&q[0]), corte(&q[1]));
        }
        assert!(cortar(&p, &Plano { n: Vec3::Z, d: 25.0 }, 1).is_none());
    }

    /// Esfera oca: a seção é um anel e a cavidade tem de continuar vazia.
    #[test]
    fn oca_vira_anel() {
        let mut m = esfera(40, |_| 0).malha;
        let b = m.v.len() as u32;
        m.v.extend(m.v.clone().iter().map(|p| *p * 0.6));
        m.t.extend(m.t.clone().iter().map(|t| [t[0] + b, t[2] + b, t[1] + b]));
        let p = peca_inteira(m, 0);
        let q = cortar(&p, &Plano { n: Vec3::Z, d: 1.0 }, 1).unwrap();
        assert_eq!(q.len(), 2);
        conferir(&q, p.volume);
        // Plano que não chega à cavidade: ela fica com a metade maior.
        let q = cortar(&p, &Plano { n: Vec3::Z, d: 15.0 }, 1).unwrap();
        assert_eq!(q.len(), 2);
        conferir(&q, p.volume);
    }

    #[test]
    fn pedacos_soltos_viram_pecas() {
        // Dois blocos unidos só na parte de baixo (um U): cortar no alto dá três peças.
        let mut m = esfera(60, |_| 0).malha;
        for p in &mut m.v {
            if p.z > 0.0 {
                p.z *= (p.x / 12.0).powi(2).min(1.5);
            }
        }
        let p = peca_inteira(m, 0);
        let q = cortar(&p, &Plano { n: Vec3::Z, d: 7.0 }, 1).unwrap();
        assert_eq!(q.len(), 3);
        conferir(&q, p.volume);
        let q2 = cortar(&q[0], &Plano { n: Vec3::Y, d: 0.0 }, 2).unwrap();
        conferir(&q2, q[0].volume);
    }
}
