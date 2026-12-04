use std::process;

fn main() {
    if let Err(err) = to::run() {
        eprintln!("error: {err}");
        process::exit(1);
    }
}
