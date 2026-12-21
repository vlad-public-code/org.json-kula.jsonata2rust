fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let e = jsonata2rust::Engine::new().compile(&a[0]).unwrap();
    println!("{}", e.explain());
}
