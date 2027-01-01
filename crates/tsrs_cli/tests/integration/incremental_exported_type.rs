// `export default a.B`, `export = a.B` and `exports.b = a.B` export all that `a.B` stands for. The declaration output
// has only the type of its value (`declare const _default: any` if it has none), and it is what an incremental check
// compares to decide whether the files importing an edited one are checked again. tsgo misses the edits below: it
// keeps the old result of use.ts.

use std::path::{Path, PathBuf};
use std::process::Command;

struct Case {
    name: &'static str,
    options: &'static str,
    // The edited file, its text and its new text.
    edited: [&'static str; 3],
    others: &'static [(&'static str, &'static str)],
}

const IMPORTS: &str = "import * as a from './a';\nimport * as b from './b';\n";
const TYPES: &[(&str, &str)] = &[
    ("a.ts", "export interface T { a: 1 }\n"),
    ("b.ts", "export interface T { b: 1 }\n"),
    ("use.ts", "import D from './m';\ndeclare const x: D;\nx.a;\n"),
];
// The value of `T` has the same type in both files, and the edited file has no error.
const TYPES_WITH_VALUES: &[(&str, &str)] = &[
    ("a.ts", "export const T = 1;\nexport interface T { a: 1 }\n"),
    ("b.ts", "export const T = 1;\nexport interface T { b: 1 }\n"),
    ("use.ts", "import D from './m';\ndeclare const x: D;\nx.a;\n"),
];
const USE_DEFAULT: &[(&str, &str)] =
    &[("use.ts", "import D from './m';\ndeclare const x: D;\nx.a;\n")];

const CASES: &[Case] = &[
    Case {
        name: "type-of-another-module",
        options: r#""module":"esnext""#,
        edited: ["m.ts", "export default a.T;\n", "export default b.T;\n"],
        others: TYPES,
    },
    Case {
        name: "type-with-a-value",
        options: r#""module":"esnext""#,
        edited: ["m.ts", "export default a.T;\n", "export default b.T;\n"],
        others: TYPES_WITH_VALUES,
    },
    Case {
        name: "isolated-modules",
        options: r#""module":"esnext","isolatedModules":true"#,
        edited: ["m.ts", "export default a.T;\n", "export default b.T;\n"],
        others: TYPES_WITH_VALUES,
    },
    Case {
        name: "export-equals",
        options: r#""module":"commonjs""#,
        edited: ["m.ts", "export = a.T;\n", "export = b.T;\n"],
        others: &[
            TYPES_WITH_VALUES[0],
            TYPES_WITH_VALUES[1],
            ("use.ts", "import D = require('./m');\ndeclare const x: D;\nx.a;\n"),
        ],
    },
    Case {
        name: "javascript",
        options: r#""module":"commonjs","allowJs":true,"checkJs":true"#,
        edited: [
            "m.js",
            "const a = require('./a');\nif (a) { exports.D = a.T; }\n",
            "const b = require('./b');\nif (b) { exports.D = b.T; }\n",
        ],
        others: &[
            TYPES_WITH_VALUES[0],
            TYPES_WITH_VALUES[1],
            ("use.ts", "import { D } from './m';\ndeclare const x: D;\nx.a;\n"),
        ],
    },
    // The same name, but its declaration is in the edited file and not in the declaration output.
    Case {
        name: "namespace-of-the-file",
        options: r#""module":"esnext""#,
        edited: [
            "m.ts",
            "namespace N { export interface T { a: 1 } }\nexport default N.T;\n",
            "namespace N { export interface T { b: 1 } }\nexport default N.T;\n",
        ],
        others: USE_DEFAULT,
    },
    // `G` is looked up as a namespace: the constant does not hide the global one.
    Case {
        name: "global-namespace-behind-a-constant",
        options: r#""module":"esnext""#,
        edited: [
            "m.ts",
            "const G = { T: 1, U: 1 };\nexport default G.T;\n",
            "const G = { T: 1, U: 1 };\nexport default G.U;\n",
        ],
        others: &[
            ("g.ts", "declare namespace G { interface T { a: 1 } interface U { b: 1 } }\n"),
            USE_DEFAULT[0],
        ],
    },
    Case {
        name: "ambient-module",
        options: r#""module":"esnext""#,
        edited: [
            "m.ts",
            "declare module 'foo' { namespace N { interface T { a: 1 } interface U { b: 1 } } export default N.T; }\n",
            "declare module 'foo' { namespace N { interface T { a: 1 } interface U { b: 1 } } export default N.U; }\n",
        ],
        others: &[("use.ts", "import D from 'foo';\ndeclare const x: D;\nx.a;\n")],
    },
    // The declaration output is the same for an export that is only a value.
    Case {
        name: "type-to-value",
        options: r#""module":"esnext""#,
        edited: ["m.ts", "export default a.T;\n", "export default null as any;\n"],
        others: TYPES,
    },
    Case {
        name: "unknown-to-value",
        options: r#""module":"esnext""#,
        edited: [
            "m.ts",
            "declare const s: any;\nexport default s.T;\n",
            "declare const s: { T: any };\nexport default s.T;\n",
        ],
        others: USE_DEFAULT,
    },
    // Two edits that fuzzing found, reduced: the imported type is an alias or a base type of another module.
    Case {
        name: "alias-of-a-third-module",
        options: r#""module":"esnext""#,
        edited: ["m.ts", "export default a.T;\n", "export default b.T;\n"],
        others: &[
            ("a.ts", "import type { U } from './c';\nexport type T = U.V;\n"),
            ("b.ts", "import * as c from './c';\nexport import T = c.W;\n"),
            (
                "c.ts",
                "export namespace U { export interface V { a: 'x' } }\nexport interface W { c: 1 }\n",
            ),
            USE_DEFAULT[0],
        ],
    },
    Case {
        name: "type-with-a-base",
        options: r#""module":"esnext""#,
        edited: ["m.ts", "export default a.T;\n", "export default b.T;\n"],
        others: &[
            ("a.ts", "export interface T { run(): Promise<void> }\n"),
            (
                "b.ts",
                "export interface T extends B { run(): void; a: `p${number}` }\nexport interface B { run(): void }\n",
            ),
            ("use.ts", "import D from './m';\ndeclare const x: D;\nx.a.run();\n"),
        ],
    },
];

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir()
        .join(format!("tsrs-incremental-exported-type-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn tsrs(dir: &Path, args: &[&str]) -> (Option<i32>, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_tsrs"))
        .args(["-p", ".", "--pretty", "false"])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(output.stderr.is_empty(), "{}", String::from_utf8_lossy(&output.stderr));
    (output.status.code(), String::from_utf8(output.stdout).unwrap())
}

// `emit`: the signature comes from the written declaration file, not from a declaration output made for it.
fn check(case: &Case, emit: bool) {
    let Case { name, options, edited: [file, before, after], others } = case;
    let dir = scratch(&format!("{name}-{emit}"));
    let config = format!(
        r#"{{"compilerOptions":{{"target":"es2022","lib":["es2022"],"types":[],"moduleResolution":"bundler","outDir":"out",{options}}},"include":["*.ts","*.js"]}}"#
    );
    std::fs::write(dir.join("tsconfig.json"), config).unwrap();
    for (path, text) in *others {
        std::fs::write(dir.join(path), text).unwrap();
    }
    let has_modules = *file == "m.ts" && others.iter().any(|(path, _)| *path == "b.ts");
    let imports = if has_modules { IMPORTS } else { "" };
    let incremental: &[&str] = if emit {
        &["--incremental", "--declaration", "--tsBuildInfoFile", "x.tsbuildinfo"]
    } else {
        &["--incremental", "--noEmit", "--tsBuildInfoFile", "x.tsbuildinfo"]
    };
    // The first run stores the hash of the text, which every edit changes. The second one stores the signature that
    // the last edit is compared with.
    let texts = [
        format!("{imports}{before}"),
        format!("{imports}{before}// edited\n"),
        format!("{imports}{after}"),
    ];
    let results = texts.map(|text| {
        std::fs::write(dir.join(file), text).unwrap();
        let incremental = tsrs(&dir, incremental);
        let uncached = tsrs(&dir, &["--noEmit", "--incremental", "false"]);
        assert_eq!(incremental.1, uncached.1, "{name}, emit: {emit}");
        uncached.1
    });
    assert_ne!(results[1], results[2], "{name}: the edit must change what use.ts reports");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_edit_of_an_exported_type_reaches_the_importing_files() {
    std::thread::scope(|scope| {
        for case in CASES {
            scope.spawn(|| {
                check(case, false);
                check(case, true);
            });
        }
    });
}

// A composite project writes a declaration file again, and has the projects that reference it checked again, only if
// its text changed.
#[test]
fn a_composite_project_keeps_an_unchanged_declaration_file() {
    let dir = scratch("composite");
    let config = r#"{"compilerOptions":{"composite":true,"lib":["es2022"],"types":[],"module":"esnext","moduleResolution":"bundler","outDir":"out"},"include":["*.ts"]}"#;
    std::fs::write(dir.join("tsconfig.json"), config).unwrap();
    for (path, text) in TYPES_WITH_VALUES {
        std::fs::write(dir.join(path), text).unwrap();
    }
    let edit = |text: &str| {
        std::fs::write(dir.join("m.ts"), format!("{IMPORTS}{text}")).unwrap();
        assert_eq!(tsrs(&dir, &[]), (Some(0), String::new()));
    };
    edit("export default a.T;\n");
    edit("export default a.T;\n// edited\n");
    let declarations = dir.join("out/m.d.ts");
    std::fs::write(&declarations, "not written again").unwrap();
    edit("export default a.T;\n// edited again\n");
    assert_eq!(std::fs::read_to_string(&declarations).unwrap(), "not written again");
    let _ = std::fs::remove_dir_all(&dir);
}
