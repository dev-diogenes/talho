//! Mede o programa sem a janela: `cargo run --release --example medir -- arquivo [detalhe] [auto|pelicula|encaixe]`

use std::time::Instant;
use talho::{arquivos, bordas, bvh::Bvh, corte, malha::Cor, suavizar::suavizar};

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let detalhe = a.get(2).and_then(|x| x.parse().ok()).unwrap_or(0.5f32);
    let metodo = match a.get(3).map(String::as_str) {
        Some("pelicula") => corte::Metodo::Pelicula,
        Some("encaixe") => corte::Metodo::Encaixe,
        _ => corte::Metodo::Auto,
    };
    let t = Instant::now();
    let mut m = arquivos::abrir(a[1].as_ref()).expect("abrir");
    let (mi, ma) = m.malha.limites();
    if (ma - mi).max_element() < 5.0 {
        let k = 150.0 / (ma - mi).max_element();
        m.malha.v.iter_mut().for_each(|p| *p *= k);
    }
    let (mi, ma) = m.malha.limites();
    let alt = (ma - mi).max_element();
    println!("abrir {:.2?}  {} triângulos  {:.0?} mm  {} cores", t.elapsed(), m.malha.t.len(), (ma - mi).to_array(), m.paleta.len());
    let t = Instant::now();
    let viz = m.malha.vizinhanca();
    println!("vizinhança {:.2?}  abertas {}  volume {:.0}", t.elapsed(), viz.iter().filter(|&&h| h == u32::MAX).count(), m.malha.volume());
    let t = Instant::now();
    let bvh = Bvh::nova(&m.malha);
    println!("bvh {:.2?}", t.elapsed());
    if m.paleta.len() == 1 {
        for (d, esc) in [(0.3, 100.0), (0.5, 100.0), (0.7, 100.0), (0.5, 60.0), (0.5, 160.0)] {
            let op = bordas::Opcoes { modo: bordas::Modo::Vales, detalhe: d, escala: alt / esc, angulo: 30.0, area_min: alt * alt * 0.002 };
            let t = Instant::now();
            println!("  detalhe {d} escala alt/{esc}: {} partes {:.2?}", bordas::detectar(&m.malha, &viz, &op).1, t.elapsed());
        }
        let op = bordas::Opcoes { modo: bordas::Modo::Vales, detalhe, escala: alt / 100.0, angulo: 30.0, area_min: alt * alt * 0.002 };
        let (p, n) = bordas::detectar(&m.malha, &viz, &op);
        m.rotulo = p.iter().map(|&k| k as u16).collect();
        m.paleta = (0..n).map(|i| Cor { nome: format!("Parte {}", i + 1), rgb: talho::malha::cor_automatica(i) }).collect();
    }
    let t = Instant::now();
    let m = suavizar(&m, &viz, 6);
    println!("suavizar {:.2?}  abertas {}", t.elapsed(), m.malha.arestas_abertas());
    let viz = m.malha.vizinhanca();
    let bvh = Bvh::nova(&m.malha);
    let t = Instant::now();
    let g = talho::grupos::agrupar(&m.malha, &m.rotulo, &viz, m.paleta.len());
    println!("agrupar {:.2?}  {} regiões", t.elapsed(), g.g.len());
    let t = Instant::now();
    let mut r = m.rotulo.clone();
    let (de, maior) = (r[g.ordem[0] as usize], g.ordem[0]);
    r.iter_mut().filter(|x| **x == de).for_each(|x| *x = 1);
    let n = talho::pintura::completar(&m.malha, &viz, &bvh, &mut r, maior, Some(de), alt * 0.017);
    println!("completar depois do balde {:.2?}  {n} triângulos", t.elapsed());
    let t = Instant::now();
    let folga = a.get(5).and_then(|x| x.parse().ok()).unwrap_or(0.0);
    let op = corte::Opcoes { metodo, folga, ..Default::default() };
    let bvh2 = Bvh::nova(&m.malha);
    let (p, lixo) = corte::dividir(&m, &bvh2, &op, &|_| {});
    println!("dividir {:.2?}  {} peças, {lixo} fragmentos descartados", t.elapsed(), p.len());
    for x in p.iter().enumerate().filter(|(i, x)| *i < 12 || x.abertas > 0 || x.volume <= 0.0).map(|x| x.1).take(40) {
        println!("  {:<14} {:?} {:>8} tri  área {:>8.0}  volume {:>9.0}  abertas {}", x.nome, x.metodo, x.malha.t.len(), x.area, x.volume, x.abertas);
    }
    let ruins = p.iter().filter(|x| x.abertas > 0 || x.volume <= 0.0).count();
    println!("soma {:.0} / original {:.0}   peças com problema: {ruins}", p.iter().map(|x| x.volume).sum::<f64>(), m.malha.volume());
    drop(bvh);
    if let Some(d) = a.get(4) {
        for x in &p {
            let k = if x.metodo == corte::Metodo::Encaixe { "E" } else { "P" };
            arquivos::salvar_stl(&x.malha, &std::path::Path::new(d).join(format!("{k}_{}.stl", x.nome))).unwrap();
        }
    }
}
