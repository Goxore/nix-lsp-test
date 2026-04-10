use dashmap::DashMap;
use std::collections::HashMap;
use tower_lsp::jsonrpc::Result;
use tower_lsp::lsp_types::*;
use tower_lsp::{Client, LanguageServer, LspService, Server};
use tree_sitter::{Parser, Query, QueryCursor, StreamingIterator};

type Documents = DashMap<Url, String>;
type CaptureMap = HashMap<String, String>;

struct Backend {
    client: Client,
    documents: Documents,
}

struct DocSpec {
    name: &'static str, //TODO insert name into the descroption
    query: &'static str,
    description: Description,
}
enum Description {
    Static(&'static str),
    Func(fn(&CaptureMap) -> String),
}
impl From<&'static str> for Description {
    fn from(s: &'static str) -> Self {
        Description::Static(s)
    }
}

impl From<fn(&CaptureMap) -> String> for Description {
    fn from(f: fn(&CaptureMap) -> String) -> Self {
        Description::Func(f)
    }
}

// main capture used to select the range in queries
const MAIN_CAPTURE: &str = "cap";

#[tokio::main]
async fn main() {
    let (service, socket) = LspService::new(|client| Backend {
        client,
        documents: DashMap::new(),
    });

    Server::new(tokio::io::stdin(), tokio::io::stdout(), socket)
        .serve(service)
        .await;
}

#[tower_lsp::async_trait]
impl LanguageServer for Backend {
    async fn initialize(&self, _: InitializeParams) -> Result<InitializeResult> {
        Ok(InitializeResult {
            capabilities: ServerCapabilities {
                hover_provider: Some(HoverProviderCapability::Simple(true)),
                text_document_sync: Some(TextDocumentSyncCapability::Kind(
                    TextDocumentSyncKind::FULL,
                )),
                ..Default::default()
            },
            ..Default::default()
        })
    }

    async fn initialized(&self, _: InitializedParams) {
        self.client
            .log_message(MessageType::INFO, "vjnixlsp initialized!")
            .await;
    }

    async fn shutdown(&self) -> Result<()> {
        Ok(())
    }

    async fn did_open(&self, p: DidOpenTextDocumentParams) {
        self.documents
            .insert(p.text_document.uri, p.text_document.text);
    }

    async fn did_change(&self, p: DidChangeTextDocumentParams) {
        if let Some(c) = p.content_changes.into_iter().last() {
            self.documents.insert(p.text_document.uri, c.text);
        }
    }

    async fn did_close(&self, p: DidCloseTextDocumentParams) {
        self.documents.remove(&p.text_document.uri);
    }

    async fn hover(&self, p: HoverParams) -> Result<Option<Hover>> {
        let uri = &p.text_document_position_params.text_document.uri;
        let pos = p.text_document_position_params.position;

        if let Some(src) = self.documents.get(uri) {
            if let Some(msg) = find_docs_at_position(&src, pos) {
                return Ok(Some(to_hover(msg)));
            }
        }

        Ok(None)
    }
}

fn to_hover(value: String) -> Hover {
    Hover {
        contents: HoverContents::Markup(MarkupContent {
            kind: MarkupKind::Markdown,
            value,
        }),
        range: None,
    }
}

fn find_docs_at_position(source: &str, pos: Position) -> Option<String> {
    let (tree, lang) = parse_tree(source)?;
    let specs = specs()
        .into_iter()
        .chain(flake_specs())
        .into_iter()
        .chain(nixpkgs_specs())
        .into_iter();

    let mut best: Option<(usize, usize, String)> = None;

    for spec in specs {
        let query = Query::new(&lang, spec.query).ok()?;
        let mut cursor = QueryCursor::new();
        let mut matches = cursor.matches(&query, tree.root_node(), source.as_bytes());

        while let Some(m) = matches.next() {
            let mut cap_node = None;
            let mut caps = CaptureMap::new();

            for c in m.captures {
                let name = query.capture_names()[c.index as usize];
                let text = &source[c.node.byte_range()];
                caps.insert(name.to_string(), text.to_string());

                if name == MAIN_CAPTURE {
                    cap_node = Some(c.node);
                }
            }

            let Some(node) = cap_node else { continue };
            if !contains(node, pos) {
                continue;
            }

            let size = node.byte_range().len();
            let capture_count = caps.len();
            let rendered = render_description(&spec.description, &caps);

            let candidate = (size, capture_count, rendered);

            // we want more captures or smaller size to select
            // something under the cursor, not a large expression
            match &best {
                None => best = Some(candidate),
                Some((best_size, best_caps, _)) => {
                    if size < *best_size || (size == *best_size && capture_count > *best_caps) {
                        best = Some(candidate);
                    }
                }
            }
        }
    }

    best.map(|(_, _, s)| s)
}

fn render_description(desc: &Description, caps: &CaptureMap) -> String {
    match desc {
        Description::Static(s) => render(s, caps),
        Description::Func(f) => f(caps),
    }
}

fn parse_tree(source: &str) -> Option<(tree_sitter::Tree, tree_sitter::Language)> {
    let mut parser = Parser::new();
    let lang: tree_sitter::Language = tree_sitter_nix::LANGUAGE.into();
    parser.set_language(&lang).ok()?;
    let tree = parser.parse(source, None)?;
    Some((tree, lang))
}

fn contains(node: tree_sitter::Node, pos: Position) -> bool {
    let s = node.start_position();
    let e = node.end_position();

    let row = pos.line as usize;
    let col = pos.character as usize;

    if row < s.row || row > e.row {
        return false;
    }

    if s.row == e.row {
        return col >= s.column && col < e.column;
    }

    if row == s.row {
        return col >= s.column;
    }

    if row == e.row {
        return col < e.column;
    }

    true
}

fn render(template: &str, caps: &CaptureMap) -> String {
    let mut out = template.to_string();

    for (k, v) in caps {
        // bit cursed lol, this is for {{placholders}}
        let key = format!("{{{{{}}}}}", k);
        out = out.replace(&key, v);
    }

    out
}

fn specs() -> Vec<DocSpec> {
    vec![
        DocSpec {
            name: "Comment",
            query: r#"(comment) @cap"#,
            description: r#"
Comment
"#
            .into(),
        },
        DocSpec {
            name: "Attribute set",
            query: r#"(attrset_expression) @cap"#,
            description: r#"
Attribute set
"#
            .into(),
        },
        DocSpec {
            name: "List",
            query: r#"(list_expression) @cap"#,
            description: r#"
List with expressions separated by whitespaces
"#
            .into(),
        },
        DocSpec {
            name: "Impure path to local nixpkgs",
            query: r#"
((spath_expression) @cap
 (#eq? @cap "<nixpkgs>"))
"#
            .into(),
            description: r#"
Path to local nixpkgs on your system.

Angle bracket syntax cannot be used in flakes.

```nix
import <nixpkgs> {}
```

importing it will result in an instance of nixpkgs
for your current system architecture.
"#
            .into(),
        },
        DocSpec {
            name: "Default Value Attribute",
            query: r#"
(formal
  name: (identifier) @id
  [
    "?"
    default: (_) @def
  ]
) @cap
"#
            .into(),
            description: r#"
The function patameter attribute,

```nix
{{id}}
```

will default to value

```nix
{{def}}
```

if not it is provided
"#
            .into(),
        },
        DocSpec {
            name: "with ...; expression",
            query: r#"
(with_expression
  (("with")
    environment: (variable_expression
      name: (identifier) @id )) @cap
  body: (_) @body )
"#
            .into(),
            description: r#"
**with** keyword brings all attributes of one expression to the scope of another.

Here, all attributes of body

```nix
{{body}}
```

could come from

```nix
{{id}}
```

without explicitly writing

```nix
{{id}}.whatever
```
"#
            .into(),
        },
        DocSpec {
            name: "Function Application",
            query: r#"
(apply_expression
  function: (_) @func
) @cap
"#
            .into(),
            description: r#"
Usage of function

```nix
{{func}}
```
"#
            .into(),
        },
        DocSpec {
            name: "Ellipses",
            query: r#"(ellipses) @cap"#,
            description: r#"
Triple-dot syntax that tells a function to omit
any extra patameter attributes.

Functions without an ellipses will throw an error
if any extra attributes get passed to them in an argument.

## Example:

```nix
({ a, b }: a + b) { a = 5; b = 5; c = 5; }

# ERROR, unexpected argument 'c'
```

## Example:

```nix
({ a, b, ... }: a + b) { a = 5; b = 5; c = 5; }

# 10
```

Widely used in NixOS modules and flakes
"#
            .into(),
        },
        DocSpec {
            name: "Path",
            query: r#"((path_fragment)) @path"#,
            description: r#"
A relative file path.
"#
            .into(),
        },
        DocSpec {
            name: "Function (with a named destructured parameter)",
            query: r#"
(function_expression
  formals: (formals) @destructured
  universal: (identifier) @param
) @cap
"#
            .into(),
            description: r#"
A function with parameter

```nix
{{param}}
```

This parameter is also destructured:

```
{{destructured}}
```

for quick access to some of it's attributes
"#
            .into(),
        },
        DocSpec {
            name: "Function (with a named parameter)",
            query: r#"
expression: (function_expression
  universal: (identifier) @param ) @cap
"#
            .into(),
            description: r#"
A function with parameter

```nix
{{param}}
```
"#
            .into(),
        },
        DocSpec {
            name: "Function (with a destructured parameter)",
            query: r#"
(function_expression
  formals: (formals) @destructured
) @cap
"#
            .into(),
            description: r#"
A function with a destructured parameter

```nix
{{destructured}}:
```

as opposed to one with a named parameter

```nix
param:
```
"#
            .into(),
        },
        DocSpec {
            name: "String",
            query: r#"(string_expression) @string"#,
            description: r#"String"#.into(),
        },
        DocSpec {
            name: "Multiline String",
            query: r#"(indented_string_expression) @string"#,
            description: r#"Multiline String"#.into(),
        },
        DocSpec {
            name: "Interpolation",
            query: r#"
(interpolation
  expression: (_) @expr
) @cap
"#
            .into(),
            description: r#"
Expression

```nix
{{expr}}
```

will be evaluated and inserted into a parent string.
"#
            .into(),
        },
        DocSpec {
            name: "let ... in ... expression",
            query: r#"
("let") @cap
("in") @cap
"#
            .into(),
            description: r#"
Can be used to assign names (bindings) to expressions for repeated use or
to improve readability.

## Example:

```nix
let
  a = 5;
in
  (a * 2) + a

# 15
```
"#
            .into(),
        },
        DocSpec {
            name: "Let Binding",
            query: r#"
(let_expression
  (binding_set
    binding: (binding
      attrpath: (_) @cap
      expression: (_) @expr)))
"#
            .into(),
            description: r#"
**{{cap}}** is a binding name that can be referenced within the let in
expression and in the expression following it.

## Example:

```nix
let
  {{cap}} = {{expr}};
in
  builtins.toString {{cap}}
```
"#
            .into(),
        },
        DocSpec {
            name: "Inherit Keyword",
            query: r#"
(inherit
  attrs: (inherited_attrs
    attr: (identifier) @id
  )
) @cap
"#
            .into(),
            description: r#"
```nix
{ inherit {{id}}; }
```

is the same as

```nix
{ {{id}} = {{id}}; }
```
"#
            .into(),
        },
    ]
}

fn nixpkgs_specs() -> Vec<DocSpec> {
    vec![
        DocSpec {
            name: "Module imports",
            query: r#"
(binding
  attrpath: (attrpath) @attr
  expression: (list_expression)
(#eq? @attr "imports")
) @cap
"#
            .into(),
            description: r#"
Modules to be imported by your configuration
"#
            .into(),
        },
        DocSpec {
            name: "Shell Hook",
            query: r#"
(apply_expression
  function: (_) @func
  argument: (attrset_expression
    (binding_set
      binding: (binding
        attrpath: (_) @cap
        expression: (_) @expr )
      (#match? @func "mkShell$")
      (#eq? @cap "shellHook")
)))
"#
            .into(),
            description: r#"
Shell command to be executed upon shell activation
"#
            .into(),
        },
        DocSpec {
            name: "Shell Packages",
            query: r#"
(apply_expression
  function: (_) @func
  argument: (attrset_expression
    (binding_set
      binding: (binding
        attrpath: (_) @cap
        expression: (_) @expr )
      (#match? @func "mkShell$")
      (#eq? @cap "packages")
)))
"#
            .into(),
            description: r#"
packages to be added to your nix shell
"#
            .into(),
        },
        DocSpec {
            name: "basic nix-command function",
            query: r#"
(source_code
  expression: (function_expression
    formals: (formals
      formal: (formal
        name: (identifier)
        default: (apply_expression
          function: (apply_expression
            function: (variable_expression
              name: (identifier))
            argument: (spath_expression) @spath )
          (#eq? @spath "<nixpkgs>")
          argument: (attrset_expression))))
  ) @cap
)
"#
            .into(),
            description: r#"
This function with one parameter,

```nix
{ pkgs ? import <nixpkgs> {} }
```

will import \<nixpkgs\> if executed via legacy 
nix-commands, but can also be supplied an instance externally.

## Example:

```nix
import ./thisfile.nix { inherit pkgs; }
```
"#
            .into(),
        },
        DocSpec {
            name: "Package List",
            query: r#"
(with_expression
  environment: (variable_expression
    name: (identifier) @i)
  body: (list_expression
    element: (variable_expression
      name: (identifier) @package
    )
  ) @cap
  (#eq? @i "pkgs")
)
"#
            .into(),
            description: r#"
Packages from this list can be taken from pkgs thanks 
to the **`with pkgs;`** expression

Search for more packages at:
https://search.nixos.org/packages?channel=unstable
"#
            .into(),
        },
        DocSpec {
            name: "Nixpkgs Instance",
            query: r#"
((identifier) @i
 (#eq? @i "pkgs")
) @cap
"#
            .into(),
            description: r#"
A nixpkgs instance.

Nixpkgs is a collection of packages, functions, nixos options.

https://github.com/nixos/nixpkgs
"#
            .into(),
        },
        DocSpec {
            name: "Nixpkgs Library",
            query: r#"
((identifier) @i
 (#eq? @i "lib")
) @cap
"#
            .into(),
            description: r#"
nixpkgs standard library.

located at:

```nix
pkgs.lib
```

in NixOS modules, should be accessed from:

```nix
{ pkgs, lib, ... }: {}
```
"#
            .into(),
        },
        DocSpec {
            name: "nixosSystem Function",
            query: r#"
(attrpath
  (identifier) @id
  (#eq? @id "nixosSystem")
) @cap
"#
            .into(),
            description: r#"
This function creates a NixOS system package.
"#
            .into(),
        },
    ]
}

fn flake_specs() -> Vec<DocSpec> {
    vec![
        DocSpec {
            name: "Flake output access",
            query: r#"
(
(variable_expression
  name: (identifier) @id )
attrpath: (attrpath
  attr: (identifier)
  attr: (identifier)
(#eq? @id "self")
) @cap
)
"#,
            description: "self refers to one of the outputs of your flake".into(),
        },
        DocSpec {
            name: "perSystem",
            query: r#"
(
(binding
  attrpath: (_) @name
  expression: (_))
(#eq? @name "perSystem")
) @cap
"#,
            description: "Persystem outputs of your flake. Outputs defined here are per system."
                .into(),
        },
        DocSpec {
            name: "String (system architecture name)",
            query: r#"
(
(string_fragment) @str
(#any-of? @str
"x86_64-linux"
"i686-linux"
"aarch64-linux"
"armv7l-linux"
"armv6l-linux"
"riscv64-linux"
"powerpc64le-linux"
"s390x-linux"
"x86_64-darwin"
"aarch64-darwin"
)
) @cap
"#,
            description: "One of the system architectures supported by nix".into(),
        },
        //         DocSpec {
        //             name: "Flake Inputs",
        //             query: r#"((identifier) @i (#eq? @i "inputs")) @cap"#,
        //             description: "Dependencies to be downloaded for your Nix project".into(),
        //         },
        //         DocSpec {
        //             name: "Flake Outputs",
        //             query: r#"((identifier) @i (#eq? @i "outputs")) @cap"#,
        //             description: "Function that produces flake outputs".into(),
        //         },
        //         DocSpec {
        //             name: "self",
        //             query: r#"((identifier) @i (#eq? @i "self")) @cap"#,
        //             description: "Your flake self reference".into(),
        //         },
        DocSpec {
            name: "nixpkgs input",
            query: r#"((identifier) @i (#eq? @i "nixpkgs")) @cap"#,
            description: "Flake input nixpkgs".into(),
        },
        DocSpec {
            name: "legacyPackages",
            query: r#"((identifier) @i (#eq? @i "legacyPackages")) @cap"#,
            description: "Legacy packages output of nixpkgs".into(),
        },
        DocSpec {
            name: "Github input url",
            query: r#"
(
  (string_fragment) @cap
  (#match? @cap "github:([^/]+)/([^/\"]+)/?([^\"]*)?")
)
"#,
            description: "GitHub flake URL format".into(),
        },
        DocSpec {
            name: "test",
            query: r#"
(attrpath) @cap

(binding
  attrpath: (attrpath)? @top
  expression: (attrset_expression
    (binding_set
      (binding
        attrpath: (attrpath) @cap))))

(binding
  attrpath: (attrpath)? @top
  expression: (_
body: 
  (attrset_expression
    (binding_set
      (binding
        attrpath: (attrpath) @cap)))))
                "#,
            description: (classify_attr as fn(&CaptureMap) -> String).into(),
        },
    ]
}

// TODO: Classify attributes
fn classify_attr(caps: &CaptureMap) -> String {
    let top = caps.get("top").map(String::as_str).unwrap_or("top");
    let cap = caps.get("cap").map(String::as_str).unwrap_or("cap");

    format!(
        "
top: {}
cap: {}
",
        top, cap
    )
}
