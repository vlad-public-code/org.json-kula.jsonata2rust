fn nb(f: f64) -> usize {
    jsonata2rust::runtime::number::js_number_to_string(f).len()
}
fn main() {
    let mut x = 0x2545F4914F6CDD1Du64;
    let v: Vec<f64> = (0..200000)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            ((x >> 11) as f64) / ((1u64 << 53) as f64) * 1000.0
        })
        .collect();
    let t = std::time::Instant::now();
    let mut n = 0usize;
    for _ in 0..5 {
        for &f in &v {
            n += nb(f);
        }
    }
    println!("{:.1} ns/number ({})", t.elapsed().as_nanos() as f64 / 1e6, n);
}
