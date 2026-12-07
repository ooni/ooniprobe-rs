use std::io::Read;
#[tokio::main(flavor = "current_thread")]
async fn main() {
    let mut cfg = String::new();
    std::io::stdin().read_to_string(&mut cfg).expect("read stdin");
    match ooniprobe_experiments::measurement::run(&cfg).await {
        Ok(m) => println!("{m}"),
        Err(e) => { eprintln!("{e}"); std::process::exit(1) }
    }
}
