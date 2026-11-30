fn main() {
    let path = std::env::args().nth(1).unwrap();
    let font = fontworks_core::open(std::path::Path::new(&path)).unwrap();
    match &font.mm {
        Some(mm) => {
            println!("apple={} axes={} masters={} named_instances={}", mm.apple, mm.family.axes.len(), mm.masters.len(), mm.named_instances.len());
            for a in &mm.family.axes {
                println!("axis {} tag={} min={} def={} max={} mapN={}", a.name, a.tag, a.minimum, a.default, a.maximum, a.map.len());
            }
            for (i, m) in mm.family.masters.iter().enumerate() {
                println!("master {i}: {} loc={:?}", m.name, m.location);
            }
            for ni in &mm.named_instances {
                println!("named instance coords={:?}", ni.coords);
            }
        }
        None => println!("no mm"),
    }
}
