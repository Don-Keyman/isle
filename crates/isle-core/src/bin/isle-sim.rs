//! Renders scripted scenarios to PNG contact sheets, so the island can be reviewed without Windows.
//!
//!   isle-sim list                       the scenarios, one per line
//!   isle-sim <scenario|all> <out dir>   runs them and writes <out dir>/<scenario>.png for each;
//!                                       a module id runs all of that module's (`isle-sim clock out`)

use isle_core::sim::scenarios;
use std::path::Path;
use std::process::exit;

fn main() {
    // The island catches a panic in a module and goes on without the module. That is right
    // for the app and wrong here: a sheet of an island that lost a module on the way would
    // pass for a result. So a panic ends the run, as it did before the island caught any.
    let report = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic| {
        report(panic);
        exit(101);
    }));
    let args: Vec<String> = std::env::args().skip(1).collect();
    let all = scenarios::all();
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["list"] => all.iter().for_each(|(name, _)| println!("{name}")),
        [which, dir] => {
            let wanted = |name: &str| which == "all" || name == which || name.strip_prefix(which).is_some_and(|rest| rest.starts_with('-'));
            let chosen: Vec<_> = all.iter().filter(|(name, _)| wanted(name)).collect();
            if chosen.is_empty() {
                eprintln!("isle-sim: no scenario called {which}. `isle-sim list` names them.");
                exit(2);
            }
            let mut failed = false;
            for (name, scenario) in chosen {
                match scenarios::run(name, *scenario, Path::new(dir)) {
                    Ok(path) => println!("{}", path.display()),
                    Err(e) => {
                        eprintln!("isle-sim: {name}: {e}");
                        failed = true;
                    }
                }
            }
            exit(failed as i32);
        }
        _ => {
            eprintln!("usage: isle-sim list\n       isle-sim <scenario|all> <out dir>");
            exit(2);
        }
    }
}
