//! Película: fecha um contorno 3D com uma superfície lisa, de área quase mínima
//! (o formato que uma bolha de sabão faria presa ao contorno).

use glam::{DVec2, DVec3, Vec3};
use rayon::prelude::*;
use spade::{AngleLimit, ConstrainedDelaunayTriangulation, HasPosition, Point2, RefinementParameters, Triangulation};
use std::collections::HashSet;

#[derive(Clone, Copy)]
struct Ponto {
    p: Point2<f64>,
    /// Posição no contorno, ou `u32::MAX` para ponto criado no refinamento.
    i: u32,
}

impl HasPosition for Ponto {
    type Scalar = f64;
    fn position(&self) -> Point2<f64> {
        self.p
    }
}

impl From<Point2<f64>> for Ponto {
    fn from(p: Point2<f64>) -> Self {
        Ponto { p, i: u32::MAX }
    }
}

pub struct Tampa {
    /// Vértices internos. Nos triângulos, o índice `n + k` é o vértice `novos[k]`,
    /// e `0..n` são os pontos do contorno.
    pub novos: Vec<Vec3>,
    pub t: Vec<[u32; 3]>,
}

/// Fecha o contorno. Os triângulos percorrem a borda no sentido do contorno dado
/// (cada aresta `i → i+1` aparece uma vez).
pub fn pelicula(contorno: &[Vec3]) -> Tampa {
    let n = contorno.len();
    if n < 3 {
        return Tampa { novos: vec![], t: vec![] };
    }
    if n == 3 {
        return Tampa { novos: vec![], t: vec![[0, 1, 2]] };
    }
    let c: Vec<DVec3> = contorno.iter().map(|p| p.as_dvec3()).collect();
    let centro = c.iter().sum::<DVec3>() / n as f64;
    let c: Vec<DVec3> = c.iter().map(|p| *p - centro).collect();
    let comprimentos: Vec<f64> = (0..n).map(|i| c[i].distance(c[(i + 1) % n])).collect();
    let perimetro: f64 = comprimentos.iter().sum();

    // Plano médio do contorno (fórmula de Newell). Vale quando o contorno, visto de
    // cima desse plano, não cruza consigo mesmo.
    let normal = (0..n).map(|i| c[i].cross(c[(i + 1) % n])).sum::<DVec3>() * 0.5;
    if normal.length() > perimetro * perimetro * 0.004 {
        let z = normal.normalize();
        let (x, y) = base(z);
        let plano: Vec<DVec2> = c.iter().map(|p| DVec2::new(p.dot(x), p.dot(y))).collect();
        if let Some((pts, t)) = triangular(&plano, &[n], &comprimentos, Some(4000.0)) {
            let mut pos: Vec<DVec3> = pts.iter().map(|p| x * p.x + y * p.y).collect();
            for i in 0..n {
                pos[i] = c[i];
            }
            let pesos = cotangentes(&pts.iter().map(|p| p.extend(0.0)).collect::<Vec<_>>(), &t);
            let mut alt: Vec<f64> = pos.iter().map(|p| p.dot(z)).collect();
            laplace(&pesos, n, &mut alt);
            for i in n..pos.len() {
                pos[i] = x * pts[i].x + y * pts[i].y + z * alt[i];
            }
            return pronto(pos, t, n, centro);
        }
    }

    // Contorno que se enrola: abre sobre um círculo e relaxa no espaço.
    let raio = perimetro / std::f64::consts::TAU;
    let mut s = 0.0;
    let circulo: Vec<DVec2> = comprimentos
        .iter()
        .map(|l| {
            let a = s / perimetro * std::f64::consts::TAU;
            s += l.max(perimetro * 1e-7);
            DVec2::from_angle(a) * raio
        })
        .collect();
    let Some((pts, t)) = triangular(&circulo, &[n], &comprimentos, Some(1200.0)) else {
        return leque(contorno);
    };
    let mut pos: Vec<DVec3> = pts.iter().map(|p| p.extend(0.0)).collect();
    let mut pesos = cotangentes(&pos, &t);
    pos[..n].copy_from_slice(&c);
    pos[n..].fill(DVec3::ZERO);
    for volta in 0..6 {
        let eixos: Vec<Vec<f64>> = (0..3)
            .into_par_iter()
            .map(|e| {
                let mut k: Vec<f64> = pos.iter().map(|p| p[e]).collect();
                laplace(&pesos, n, &mut k);
                k
            })
            .collect();
        for (i, p) in pos.iter_mut().enumerate() {
            *p = DVec3::new(eixos[0][i], eixos[1][i], eixos[2][i]);
        }
        if volta < 5 {
            pesos = cotangentes(&pos, &t);
        }
    }
    pronto(pos, t, n, centro)
}

fn pronto(pos: Vec<DVec3>, t: Vec<[u32; 3]>, n: usize, centro: DVec3) -> Tampa {
    Tampa { novos: pos[n..].iter().map(|p| (*p + centro).as_vec3()).collect(), t }
}

fn leque(c: &[Vec3]) -> Tampa {
    let n = c.len() as u32;
    let meio = c.iter().sum::<Vec3>() / n as f32;
    Tampa { novos: vec![meio], t: (0..n).map(|i| [i, (i + 1) % n, n]).collect() }
}

fn base(z: DVec3) -> (DVec3, DVec3) {
    let x = z.any_orthonormal_vector();
    (x, z.cross(x))
}

/// Triangula o interior dos polígonos (cada um com `lacos[k]` pontos seguidos em `p`; os de
/// dentro são furos). Com `faces`, cria pontos internos para chegar perto desse número de
/// triângulos. `None` se algum polígono se cruza.
pub(crate) fn triangular(p: &[DVec2], lacos: &[usize], comprimentos: &[f64], faces: Option<f64>) -> Option<(Vec<DVec2>, Vec<[u32; 3]>)> {
    let n = p.len();
    // Ponto seguinte no mesmo polígono.
    let mut seg = Vec::with_capacity(n);
    for &k in lacos {
        let i = seg.len();
        seg.extend((0..k).map(|j| i + (j + 1) % k));
    }
    let mut cdt = ConstrainedDelaunayTriangulation::<Ponto>::new();
    let mut h = Vec::with_capacity(n);
    for (i, q) in p.iter().enumerate() {
        h.push(cdt.insert(Ponto { p: Point2::new(q.x, q.y), i: i as u32 }).ok()?);
        if cdt.num_vertices() != i + 1 {
            return None; // dois pontos no mesmo lugar
        }
    }
    for i in 0..n {
        let (a, b) = (h[i], h[seg[i]]);
        if !cdt.can_add_constraint(a, b) {
            return None;
        }
        cdt.add_constraint(a, b);
        // Se a aresta passou por cima de outro ponto, ela foi quebrada em pedaços.
        cdt.get_edge_from_neighbors(a, b)?;
    }
    let mut l = comprimentos.to_vec();
    l.sort_by(f64::total_cmp);
    let area = (0..n).map(|i| p[i].perp_dot(p[seg[i]])).sum::<f64>().abs() * 0.5;
    let passo = (l[n / 2] * 2.0).max((area / faces.unwrap_or(1.0)).sqrt());
    let r = cdt.refine(
        RefinementParameters::<f64>::new()
            .keep_constraint_edges()
            .exclude_outer_faces(true)
            .with_angle_limit(AngleLimit::from_deg(if faces.is_some() { 20.0 } else { 0.0 }))
            .with_max_allowed_area(passo * passo * if faces.is_some() { 0.6 } else { 1e9 })
            .with_max_additional_vertices(if faces.is_some() { 20_000 } else { 0 }),
    );
    let fora: HashSet<_> = r.excluded_faces.into_iter().collect();

    let mut troca = vec![u32::MAX; cdt.num_vertices()];
    let mut pts = p.to_vec();
    for v in cdt.vertices() {
        let d = *v.data();
        troca[v.fix().index()] = if d.i != u32::MAX {
            d.i
        } else {
            pts.push(DVec2::new(d.p.x, d.p.y));
            pts.len() as u32 - 1
        };
    }
    let t: Vec<[u32; 3]> = cdt
        .inner_faces()
        .filter(|f| !fora.contains(&f.fix()))
        .map(|f| f.vertices().map(|v| troca[v.fix().index()]))
        .collect();
    // Confere a topologia: cada aresta do contorno uma vez, e só elas sem par.
    let mut dirigidas = HashSet::with_capacity(t.len() * 3);
    for f in &t {
        for k in 0..3 {
            if !dirigidas.insert((f[k], f[(k + 1) % 3])) {
                return None;
            }
        }
    }
    let soltas = dirigidas.iter().filter(|(a, b)| !dirigidas.contains(&(*b, *a))).count();
    let todas = (0..n).all(|i| dirigidas.contains(&(i as u32, seg[i] as u32)));
    (soltas == n && todas).then_some((pts, t))
}

/// Vizinhos de cada vértice com o peso da cotangente.
fn cotangentes(p: &[DVec3], t: &[[u32; 3]]) -> Vec<Vec<(u32, f64)>> {
    let mut w: Vec<Vec<(u32, f64)>> = vec![vec![]; p.len()];
    for f in t {
        for k in 0..3 {
            let (a, b, o) = (f[k], f[(k + 1) % 3], f[(k + 2) % 3]);
            let (u, v) = (p[a as usize] - p[o as usize], p[b as usize] - p[o as usize]);
            let c = (u.dot(v) / u.cross(v).length().max(1e-12)).clamp(0.02, 50.0) * 0.5;
            for (i, j) in [(a, b), (b, a)] {
                match w[i as usize].iter_mut().find(|x| x.0 == j) {
                    Some(x) => x.1 += c,
                    None => w[i as usize].push((j, c)),
                }
            }
        }
    }
    w
}

/// Resolve a equação de Laplace com os `n` primeiros valores fixos (gradiente conjugado).
fn laplace(w: &[Vec<(u32, f64)>], n: usize, x: &mut [f64]) {
    let m = x.len();
    if m == n {
        return;
    }
    let diag: Vec<f64> = w.iter().map(|v| v.iter().map(|k| k.1).sum::<f64>().max(1e-12)).collect();
    let aplicar = |x: &[f64], i: usize, so_livres: bool| -> f64 {
        let viz = w[i].iter().filter(|k| !so_livres || k.0 as usize >= n);
        diag[i] * x[i] - viz.map(|k| k.1 * x[k.0 as usize]).sum::<f64>()
    };
    let mut r: Vec<f64> = (n..m).map(|i| -aplicar(x, i, false)).collect();
    let mut p = vec![0.0; m];
    for i in n..m {
        p[i] = r[i - n] / diag[i];
    }
    let mut rz: f64 = (n..m).map(|i| r[i - n] * p[i]).sum();
    let alvo = rz.abs() * 1e-10 + 1e-24;
    for _ in 0..2000 {
        if rz <= alvo {
            break;
        }
        let ap: Vec<f64> = (n..m).map(|i| aplicar(&p, i, true)).collect();
        let pap: f64 = (n..m).map(|i| p[i] * ap[i - n]).sum();
        if pap <= 0.0 {
            break;
        }
        let a = rz / pap;
        for i in n..m {
            x[i] += a * p[i];
            r[i - n] -= a * ap[i - n];
        }
        let novo: f64 = (n..m).map(|i| r[i - n] * r[i - n] / diag[i]).sum();
        let b = novo / rz;
        rz = novo;
        for i in n..m {
            p[i] = r[i - n] / diag[i] + b * p[i];
        }
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    fn area(c: &[Vec3], t: &Tampa) -> f32 {
        let v: Vec<Vec3> = c.iter().chain(&t.novos).copied().collect();
        t.t.iter().map(|f| (v[f[1] as usize] - v[f[0] as usize]).cross(v[f[2] as usize] - v[f[0] as usize]).length() * 0.5).sum()
    }

    #[test]
    fn circulo_plano() {
        let c: Vec<Vec3> = (0..200).map(|i| (i as f32 / 200.0 * std::f32::consts::TAU).sin_cos()).map(|(s, k)| Vec3::new(k, s, 3.0) * 5.0).collect();
        let t = pelicula(&c);
        assert!((area(&c, &t) - 78.5).abs() < 0.2);
        assert!(t.novos.iter().all(|p| (p.z - 15.0).abs() < 1e-3));
    }

    #[test]
    fn furo_fica_vazio() {
        let anel = |r: f64, k: usize, s: f64| (0..k).map(move |i| DVec2::from_angle(s * i as f64 / k as f64 * std::f64::consts::TAU) * r);
        let p: Vec<DVec2> = anel(10.0, 90, 1.0).chain(anel(4.0, 40, -1.0)).collect();
        for faces in [None, Some(500.0)] {
            let (v, t) = triangular(&p, &[90, 40], &vec![0.6; 130], faces).unwrap();
            let a: f64 = t.iter().map(|f| (v[f[1] as usize] - v[f[0] as usize]).perp_dot(v[f[2] as usize] - v[f[0] as usize]) * 0.5).sum();
            assert!((a - std::f64::consts::PI * 84.0).abs() < 1.0, "{a}");
            assert_eq!(v.len() > 130, faces.is_some());
        }
    }

    #[test]
    fn contorno_em_c_nao_transborda() {
        // Ferradura: a área tem de ser a da ferradura, não a do círculo inteiro.
        let mut c = vec![];
        for i in 0..=100 {
            let a = 0.4 + i as f32 / 100.0 * (std::f32::consts::TAU - 0.8);
            c.push(Vec3::new(a.cos(), a.sin(), 0.0) * 10.0);
        }
        for i in (0..=100).rev() {
            let a = 0.4 + i as f32 / 100.0 * (std::f32::consts::TAU - 0.8);
            c.push(Vec3::new(a.cos(), a.sin(), 0.0) * 7.0);
        }
        let t = pelicula(&c);
        let certo = (std::f32::consts::TAU - 0.8) / 2.0 * (100.0 - 49.0);
        assert!((area(&c, &t) - certo).abs() < 1.0, "{} {}", area(&c, &t), certo);
    }

    #[test]
    fn contorno_enrolado_fecha() {
        // Costura de bola de tênis: não tem projeção plana sem cruzar.
        let c: Vec<Vec3> = (0..300)
            .map(|i| {
                let a = i as f32 / 300.0 * std::f32::consts::TAU;
                Vec3::new(3.0 * a.cos() + (3.0 * a).cos(), 3.0 * a.sin() - (3.0 * a).sin(), 3.4 * (2.0 * a).sin())
            })
            .collect();
        let t = pelicula(&c);
        assert!(t.t.len() >= 298);
        assert!(t.novos.iter().all(|p| p.is_finite() && p.length() < 5.0));
    }
}
