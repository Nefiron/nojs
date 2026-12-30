/// How a balance in -1..=1 reads to a person.
pub fn describe(balance: f64) -> String {
    let p = (balance * 100.0).round() as i32;
    match p {
        0 => "Both sides equal".into(),
        -100 => "Left only".into(),
        100 => "Right only".into(),
        p if p < 0 => format!("{}% towards left", -p),
        p => format!("{p}% towards right"),
    }
}
