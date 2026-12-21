use crate::run;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

/// A file that is deleted when it is no longer needed.
struct File(PathBuf);

impl File {
    fn new(contents: &str) -> Self {
        Self::ending(contents, "")
    }

    /// A file whose name ends in `end`.
    fn ending(contents: &str, end: &str) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("profv-test-{}-{n}{end}", std::process::id()));
        std::fs::write(&path, contents).unwrap();
        File(path)
    }

    /// Run a command, whose first word is followed by the file.
    fn run(&self, command: &str) -> anyhow::Result<String> {
        let mut words: Vec<_> = command.split(' ').map(str::to_owned).collect();
        words.insert(1, self.0.to_str().unwrap().to_owned());
        words.insert(0, "profv".to_owned());
        run(words)
    }

    fn json(&self, command: &str) -> Value {
        serde_json::from_str(&self.run(&format!("{command} --json")).unwrap()).unwrap()
    }

    fn contents(&self) -> String {
        std::fs::read_to_string(&self.0).unwrap()
    }

    fn error(&self, command: &str) -> String {
        format!("{:#}", self.run(command).unwrap_err())
    }
}

impl Drop for File {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn folded() -> File {
    File::new("main;parse;read 6\nmain;parse;alloc 2\nmain;alloc 1\nmain;[libc.so.6] 1\n")
}

fn eprof() -> File {
    File::new(
        r#"(:eprof 1 :mode :time :profiling-start 0 :profiling-end 40
 :functions (("main") ("f") ("g")) :stacks ((0 nil) (1 0) (2 0))
 :threads ((:name "main" :samples ((1 10) (1 20) (2 30))
            :markers ((:user "load" 5 25 :details "a.txt") (:user "load" 30 nil)
                      (:gc "GC" 12 13)))
           (:name "worker 1" :samples ((2 10)) :markers nil)
           (:name "worker 2" :samples ((2 10)) :markers nil)))"#,
    )
}

#[test]
fn report_text() {
    let text = folded().run("report").unwrap();
    assert_eq!(
        text,
        "10 samples, thread \"all\"

      Self      %       Total      %  Function
         6  60.0%           6  60.0%  read
         3  30.0%           3  30.0%  alloc
         1  10.0%           1  10.0%  [libc.so.6]
         0   0.0%          10 100.0%  main
         0   0.0%           8  80.0%  parse
"
    );
    let text = folded().run("report --by-total -n 2").unwrap();
    assert!(text.contains("3 functions more: use --limit 0"), "{text}");
    assert!(text.find("main").unwrap() < text.find("parse").unwrap());
}

#[test]
fn report_json() {
    let value = folded().json("report --search alloc");
    assert_eq!((&value["version"], &value["shown"]["weight"]), (&json!(1), &json!(10.0)));
    let functions = value["functions"].as_array().unwrap();
    assert_eq!(functions.len(), 1);
    assert_eq!(functions[0]["name"], "alloc");
    assert_eq!(functions[0]["selfPercent"], 30.0);
}

#[test]
fn tree_text() {
    let text = folded().run("tree --min-percent 15").unwrap();
    assert_eq!(
        text,
        "10 samples, thread \"all\"

     Total      %        Self  Function
        10 100.0%           -  main
         8  80.0%           -    parse
         6  60.0%           6      read
         2  20.0%           2      alloc

Subtrees left out: 2 with less than 15% (--min-percent)
"
    );
    let value = folded().json("tree --inverted --depth 1");
    assert_eq!(
        value["nodes"][1],
        json!({
        "depth": 0, "name": "alloc", "self": 3.0, "total": 3.0, "totalPercent": 30.0})
    );
    assert_eq!(value["omittedSubtrees"]["byDepth"], 4);
    assert_eq!(folded().json("tree -n 1")["omittedSubtrees"]["byLimit"], 3);
}

#[test]
fn transforms_apply_in_order() {
    let names = |command: &str| -> Vec<String> {
        let value = folded().json(command);
        let functions = value["functions"].as_array().unwrap().iter();
        functions.map(|f| format!("{} {}", f["name"].as_str().unwrap(), f["total"])).collect()
    };
    assert_eq!(names("report --focus parse"), ["read 6.0", "alloc 2.0", "parse 8.0"]);
    assert_eq!(names("report --drop alloc --focus parse"), ["read 6.0", "parse 6.0"]);
    // Nothing is left to focus on.
    assert!(names("report --merge parse --focus parse").is_empty());
    assert_eq!(names("report --focus parse --merge parse"), ["read 6.0", "alloc 2.0"]);
    assert_eq!(
        names("report --collapse parse --drop alloc"),
        ["parse 8.0", "[libc.so.6] 1.0", "main 9.0"]
    );
    assert_eq!(names("report --filter LIBC"), ["[libc.so.6] 1.0", "main 1.0"]);
    assert_eq!(names("report --collapse-group libc.so.6 --search libc"), ["libc.so.6 1.0"]);
}

#[test]
fn callers() {
    let value = folded().json("callers alloc");
    assert_eq!(value["function"]["total"], 3.0);
    let callers = value["callers"].as_array().unwrap();
    assert_eq!(callers[0]["name"], "parse");
    assert_eq!((&callers[0]["weight"], &callers[1]["weight"]), (&json!(2.0), &json!(1.0)));
    let text = folded().run("callers parse").unwrap();
    assert!(text.contains("         8 100.0%    main\n         8 100.0%  parse\n"), "{text}");
    assert!(text.contains("running in 0 (0.0%)"), "{text}");
}

#[test]
fn wrong_names_say_what_there_is() {
    let file = folded();
    assert_eq!(file.error("callers pars"), "there is no function \"pars\", but there is \"parse\"");
    assert_eq!(file.error("report --drop nope"), "there is no function \"nope\"");
    assert!(file.error("report --thread x").contains("only \"all\""));
    assert!(file.error("report --range 1,2").contains("no ranges"));
    assert!(file.error("report --event x").contains("no events"));
    assert!(file.error("markers").contains("no markers"));
    assert!(file.error("callers read --drop read").contains("not in the samples shown"));
    let many = File::new("main (a.py:1);main (b.py:2) 3\n");
    let error = many.error("callers main");
    assert!(
        error.contains("2 functions \"main\": \"main (a.py:1)\", \"main (b.py:2)\""),
        "{error}"
    );
    assert!(File::new("nothing here").error("info").contains("unknown format"));
}

#[test]
fn threads_and_ranges() {
    let file = eprof();
    let weight = |options: &str| file.json(&format!("report{options}"))["shown"]["weight"].clone();
    assert_eq!(weight(""), 5.0);
    assert_eq!(weight(" --thread main"), 3.0);
    assert_eq!(weight(" --thread WORKER"), 2.0);
    assert_eq!(weight(" --thread main --range 10ms,20ms"), 1.0);
    assert_eq!(weight(" --thread main --range 0.015,"), 2.0);
    assert!(file.error("report --range 5s,1s").contains("empty"));
    assert!(file.error("report --range 5x,9").contains("not a time"));
    let text = file.run("report --thread worker --range ,10ms").unwrap();
    assert!(text.starts_with("2 of 5 samples, 2 of 3 threads, 0.0 ms to 10.0 ms\n"), "{text}");
}

#[test]
fn markers() {
    let file = eprof();
    let value = file.json("markers");
    assert_eq!(
        value["names"][0],
        json!({
        "name": "load", "count": 2, "totalMs": 30.0, "maxMs": 20.0})
    );
    let count = |options: &str| file.json(&format!("markers{options}"))["shown"]["markers"].clone();
    assert_eq!(count(""), 3);
    assert_eq!(count(" --min-duration 10ms"), 2);
    assert_eq!(count(" --search txt"), 1);
    assert_eq!(count(" --range 12ms,14ms"), 2);
    assert_eq!(count(" --thread worker"), 0);
    let text = file.run("markers --list").unwrap();
    assert!(text.contains("5.0 ms      20.0 ms  load: a.txt  [main]"), "{text}");
    assert!(text.contains("10.0 ms+  load"), "{text}");
}

#[test]
fn info() {
    let file = eprof();
    let value = file.json("info");
    assert_eq!((&value["durationMs"], &value["mode"]), (&json!(40.0), &json!("time")));
    assert_eq!(value["threads"][0]["markers"], 3);
    let text = file.run("info").unwrap();
    assert!(text.contains("           3        3  main\n"), "{text}");
}

#[test]
fn info_of_counters() {
    // Firefox's, of two processes.
    let fixture = include_str!("../../formats/tests/firefox-new.json");
    let counter = |pid: &str, thread: usize, name: &str, label: &str| {
        format!(
            r#"{{"name": "{name}", "pid": "{pid}", "mainThreadIndex": {thread},
                "samples": {{"length": 1, "time": [501], "count": [1]}},
                "display": {{"graphType": "line-rate", "unit": "bytes", "label": "{label}"}}}}"#
        )
    };
    let counters = [
        counter("10", 0, "malloc", "Memory"),
        counter("11", 1, "malloc", "Memory"),
        counter("10", 0, "processCPU", "Process CPU"),
    ];
    let end = r#""markers": {"length": 0, "name": []}}]}"#;
    let with = format!(
        r#""markers": {{"length": 0, "name": []}}}}], "counters": [{}]}}"#,
        counters.join(",")
    );
    let file = File::new(&fixture.replace(end, &with));
    let text = file.run("info").unwrap();
    assert!(text.contains("Counters:  Memory (2 processes), Process CPU\n"), "{text}");
    let value = file.json("info");
    let counter = json!({"name": "Memory", "thread": "other (child 11)", "samples": 1});
    assert_eq!(value["counters"][1], counter);
}

#[test]
fn export() {
    let file = eprof();
    let output = |extension| {
        let name = format!("{}{extension}", file.0.display());
        File(PathBuf::from(name))
    };
    let (json, folded) = (output(".json"), output(".folded"));
    let text = file.run(&format!("export {}", json.0.display())).unwrap();
    assert!(text.starts_with("Wrote the whole profile to "), "{text}");
    assert_eq!(json.json("report")["functions"], file.json("report")["functions"]);
    let error = file.error(&format!("export {}", json.0.display()));
    assert!(error.ends_with("already exists"), "{error}");
    file.run(&format!("export {} --force", json.0.display())).unwrap();
    let error = file.error(&format!("export {} --force --drop f", json.0.display()));
    assert!(error.contains("whole profile"), "{error}");
    file.run(&format!("export {} --drop f", folded.0.display())).unwrap();
    assert_eq!(std::fs::read_to_string(&folded.0).unwrap(), "main;g 3\n");
}

#[test]
fn diff() {
    let old = folded();
    let new = File::new("main;parse;read 2\nmain;parse;alloc 2\nmain;write 4\n");
    let both = format!("diff {} -n 2", new.0.display());
    let text = old.run(&both).unwrap();
    let lines: Vec<_> = text.lines().skip(5).collect();
    let words = |line: &str| line.split_whitespace().map(str::to_owned).collect::<Vec<_>>();
    assert_eq!(words(lines[0]), ["-", "50.0", "+50.0", "-", "50.0", "+50.0", "write"]);
    assert_eq!(words(lines[1]), ["60.0", "25.0", "-35.0", "60.0", "25.0", "-35.0", "read"]);
    let json = old.json(&format!("{both} --absolute"));
    let functions = json["functions"].as_array().unwrap();
    let read = functions.iter().find(|f| f["name"] == "read").unwrap();
    assert_eq!(
        (&read["oldSelf"], &read["newSelf"], &read["selfChange"]),
        (&json!(6.0), &json!(2.0), &json!(-4.0))
    );
    assert_eq!(json["omitted"], 4);
}

#[test]
fn diff_tree() {
    let old = folded();
    let new = File::new("main;parse;read 2\nmain;parse;alloc 2\nmain;write 4\n");
    let text = old.run(&format!("diff {} --tree -m 15", new.0.display())).unwrap();
    let lines: Vec<_> = text.lines().skip(5).map(str::trim_end).collect();
    let words = |line: &str| line.split_whitespace().map(str::to_owned).collect::<Vec<_>>();
    assert_eq!(words(lines[0]), ["100.0", "100.0", "+0.0", "main"]);
    assert_eq!(words(lines[1]), ["-", "50.0", "+50.0", "write"]);
    assert_eq!(words(lines[2]), ["80.0", "50.0", "-30.0", "parse"]);
    assert!(lines[3].ends_with("      read"), "{:?}", lines[3]);
    assert!(text.contains("Subtrees left out: 2 with less than 15% in both"), "{text}");
    let json = old.json(&format!("diff {} --tree", new.0.display()));
    assert_eq!(json["nodes"][2]["depth"], 1);
    assert_eq!(json["nodes"][2]["oldTotalPercent"], 80.0);
    assert!(old.error(&format!("diff {} --depth 2", new.0.display())).contains("--tree"));
}

#[test]
fn web() {
    use crate::web::{Server, encode};
    use std::io::{Read, Write};
    assert_eq!(
        encode("http://127.0.0.1:80/a b/p.json"),
        "http%3A%2F%2F127.0.0.1%3A80%2Fa%20b%2Fp.json"
    );
    let server = Server::new(b"{}".to_vec()).unwrap();
    let url = server.url().unwrap();
    assert!(
        server
            .page()
            .unwrap()
            .starts_with("https://profiler.firefox.com/from-url/http%3A%2F%2F127.0.0.1%3A")
    );
    let (address, path) = url.strip_prefix("http://").unwrap().split_once('/').unwrap();
    let address = address.to_owned();
    let ask = move |request: String| {
        let mut stream = std::net::TcpStream::connect(&address).unwrap();
        stream.write_all(request.as_bytes()).unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).unwrap();
        answer
    };
    let path = format!("/{path}");
    let thread = std::thread::spawn(move || server.serve(Some(3)).unwrap());
    let answer = ask(format!(
        "GET {path} HTTP/1.1\r\nHost: x\r\nOrigin: https://profiler.firefox.com\r\n\r\n"
    ));
    assert!(answer.starts_with("HTTP/1.1 200 OK"), "{answer}");
    assert!(answer.contains("Access-Control-Allow-Origin: https://profiler.firefox.com"));
    assert!(answer.ends_with("\r\n\r\n{}"));
    assert!(ask(format!("OPTIONS {path} HTTP/1.1\r\n\r\n")).starts_with("HTTP/1.1 204"));
    // Others don't know where it is.
    assert!(ask("GET /profile.json HTTP/1.1\r\n\r\n".into()).starts_with("HTTP/1.1 404"));
    assert_eq!(thread.join().unwrap(), 1);
}

#[test]
fn source() {
    let code =
        File::ending("def main():\n    load()\n    work()\n\ndef work():\n    pass\n", ".py");
    let name = code.0.file_name().unwrap().to_str().unwrap().to_owned();
    let profile = File::new(&format!(
        "main ({name}:2);load (b.py:9) 1\nmain ({name}:3);work ({name}:6) 3\nmain ({name}:3) 1\n"
    ));
    let text = profile.run("source main -C 0").unwrap();
    let lines: Vec<_> = text.lines().collect();
    assert_eq!(lines[1], code.0.to_str().unwrap());
    assert_eq!(lines[4].split_whitespace().collect::<Vec<_>>(), ["-", "1", "2", "load()"]);
    assert_eq!(lines[5].split_whitespace().collect::<Vec<_>>(), ["1", "4", "3", "work()"]);
    let json = profile.json("source work");
    assert_eq!(json["lines"][0]["text"], "    pass");
    assert_eq!(json["lines"][0]["self"], 3.0);
    let missing = File::new("main (nowhere.py:2);f (nowhere.py:5) 1\n");
    assert!(missing.run("source main").unwrap().contains("Can't find nowhere.py: use --root"));
    assert!(missing.error("source main --addresses").contains("no addresses"));
}

#[test]
fn asm() {
    // Without a binary, it says why: disassembly itself is tested in formats.
    let profile = File::new("main;f 3\nmain 1\n");
    let text = profile.run("asm f").unwrap();
    assert_eq!(text.lines().nth(1), Some("Its binary is unknown."));
    let json = profile.json("disassemble main");
    assert_eq!(json["function"]["total"], 4.0);
    assert_eq!(json["problem"], "Its binary is unknown");
    assert!(profile.error("asm nothing").contains("nothing"));
}

#[test]
fn only_code_or_native() {
    let file = File::new(&eprof().contents().replace(r#"("g")"#, r#"("g" :kind :foreign)"#));
    let code = file.run("report --only code").unwrap();
    assert!(code.starts_with("5 samples, all 3 threads, Lisp only\n"), "{code}");
    assert!(code.contains("         3  60.0%           5 100.0%  main\n"), "{code}");
    let native = file.run("report --only native").unwrap();
    assert!(native.starts_with("3 of 5 samples, all 3 threads, Native only\n"), "{native}");
    assert!(native.contains("         3 100.0%           3 100.0%  g\n"), "{native}");
}
