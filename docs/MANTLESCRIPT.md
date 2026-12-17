# Mantlescript: emulating page JavaScript without a JavaScript engine

Mantle on Linux is an extremely lightweight browser. **It contains no
JavaScript engine and implements no ECMAScript runtime.** Page `<script>`
JavaScript is never executed as JavaScript. It is **emulated**: the
`mantlescript` crate recognizes a bounded set of JavaScript source patterns and
lowers each one into Mantlescript operations, which a small Rust-native
Mantlescript runtime executes against a lightweight DOM.

No V8, SpiderMonkey, JavaScriptCore, QuickJS, Boa or Node.js is linked, and no
JavaScript interpreter, bytecode VM or JIT is written in this repository.

## Pipeline

```
HTML bytes
  -> html::parse_html            lightweight DOM tree (mantlescript::dom)
  -> inline/external <script>    collected in document order
  -> js::lower                   JavaScript patterns -> Mantlescript ops (js::Stmt)
  -> runtime::Runtime            executes Mantlescript ops on the DOM
  -> mantle-browser              text layout, --dump-dom, --dump-emulation
```

Native capability calls (`navigator.rustscript.*`) go straight from the
Mantlescript runtime to the existing `rustscript-core` broker. The caller
identity is the page token the browser created for the document URL; script
text never supplies it. There is no JavaScript native-call adapter.

## Emulated JavaScript patterns

| JavaScript pattern | Mantlescript operation |
| --- | --- |
| `let` / `const` / `var x = e`, `x = e`, `x += e`, `x++` | `bind` / `set` |
| `document.getElementById(id)`, `document.querySelector(sel)`, `el.querySelector(sel)` | element lookup (tag, `#id`, `.class`, `[attr]`, comma lists) |
| `document.createElement(tag)`, `createTextNode(text)` | create node |
| `el.textContent`, `el.innerHTML`, `el.id`, `el.className`, `el.value` read/write | property access / `set-property` |
| `el.setAttribute`, `getAttribute`, `hasAttribute`, `removeAttribute` | attribute ops |
| `parent.appendChild(child)`, `append`, `remove`, `removeChild` | tree ops |
| `document.title` read/write, `document.body` | document ops |
| `console.log/info/warn/error/debug(...)`, `alert(...)` | console output |
| `el.addEventListener(type, function () {...})` or named function | listener registration; run with `--click` or interactive `click` |
| `if / else if / else`, `while`, C-style `for` | `if`, `while`, `for` (bounded by a step budget) |
| `function name(a, b) {...}`, `return`, calls to such functions | `function`, `return`, call (bounded depth) |
| arithmetic, comparison, `===`/`!==`, `&&`, `||`, `!`, string `+` | expression ops (typed; no JavaScript coercion table) |
| `String(x)`, `Number(x)` | conversions |
| `navigator.rustscript.abiVersion()`, `.capabilities()`, `.probeAdd(a, b)` | native diagnostic call through `rustscript-core` |

## Unemulated constructs

Anything outside the table is recorded as `UNEMULATED` with a reason, shown by
`--dump-emulation`, and skipped at run time. Examples: object and array
literals, regular expressions, template literals, arrow functions (which
are not accepted as listeners), classes, `new`, `typeof`, promises and
`fetch`, `async`/`await`, `try`/`catch`, `switch`, modules, indexed property
access, selector combinators, `querySelectorAll` node lists, and unknown
properties or methods. Mantle reports these honestly instead of guessing
JavaScript behaviour.

This emulation is intentionally partial. It is not JavaScript compatibility,
not a JavaScript engine, and not evidence for any Gate A result.
