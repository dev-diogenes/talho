//! Lê arquivos gravados e diz se estão fechados: `conferir a.stl b.stl …`
fn main() {
    for a in std::env::args().skip(1) {
        let m = talho::arquivos::abrir(a.as_ref()).expect("abrir");
        let viz = m.malha.vizinhanca();
        let mut d = std::collections::HashMap::new();
        for t in &m.malha.t {
            let mut k = *t;
            k.sort();
            *d.entry(k).or_insert(0) += 1;
        }
        let nome = std::path::Path::new(&a).file_name().unwrap().to_string_lossy().into_owned();
        println!("{nome:<28} abertas {:<4} faces duplicadas {}", viz.iter().filter(|&&h| h == u32::MAX).count(), d.values().filter(|&&n| n > 1).count());
    }
}
