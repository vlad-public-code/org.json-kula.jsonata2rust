fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let e = jsonata2rust::Engine::new();
    for (n, x) in [("fast", e.compile(&a[0]).unwrap()), ("ref", e.compile_reference(&a[0]).unwrap())] {
        let doc = e.parse_json(&a[1]).unwrap();
        let js: serde_json::Value = serde_json::from_str(&a[1]).unwrap();
        let mut sc = jsonata2rust::Scratch::new();
        let mut b = Vec::new();
        x.evaluate(&doc, &mut sc).unwrap().write_json(&mut b).unwrap();
        println!("{n} doc  : {}", String::from_utf8(b).unwrap());
        let mut b = Vec::new();
        x.evaluate_serde(&js, &mut sc).unwrap().write_json(&mut b).unwrap();
        println!("{n} serde: {}", String::from_utf8(b).unwrap());
    }
}
