// Standalone probe of the copypasta clipboard read path (no GUI).
use copypasta::{ClipboardContext, ClipboardProvider};
use std::panic::{catch_unwind, AssertUnwindSafe};

fn main() {
    println!("copypasta clipboard probe (pid={})", std::process::id());
    let mut clip = ClipboardContext::new().expect("clipboard context");
    for i in 0..5 {
        let r = catch_unwind(AssertUnwindSafe(|| clip.get_contents()));
        match r {
            Ok(Ok(text)) => println!("  attempt {}: ok, {} chars '{}'", i, text.len(), &text[..text.len().min(60)]),
            Ok(Err(e)) => println!("  attempt {}: error {:?}", i, e),
            Err(e) => println!("  attempt {}: panic caught", i),
        }
    }
    println!("probe finished, exit status 0");
    let text = catch_unwind(AssertUnwindSafe(|| clip.get_contents()));
    match text {
        Ok(Ok(t)) => println!("final: {} chars, first 60 = {:?}", t.len(), &t[..t.len().min(60)]),
        Ok(Err(e)) => println!("final err: {:?}", e),
        Err(_) => println!("final panic"),
    }
    std::thread::sleep(std::time::Duration::from_secs(1));
    println!("done");
}
