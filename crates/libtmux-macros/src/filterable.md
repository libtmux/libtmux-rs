Derive a stable typed filter schema for a named struct.

The required `target` is the stable name embedded in portable expressions.
Every supported field produces one member of the generated `<Type>Fields`
companion. Bring `libtmux::query::Filterable` into scope to call
`filter_fields`.

Enable `libtmux`'s `derive` feature and use its root `Filterable`
re-export. The facade's `blocking` and `tokio` namespaces also export it
when their features are enabled. A direct dependency on `libtmux-macros`
must exactly match the `libtmux` version because the expansion uses its
query API.

When several Cargo dependency names refer to the same package, select the
active one with `#[filterable(crate = "api")]`, using your dependency's name.

# Examples

```
# extern crate renamed_libtmux as libtmux;
use libtmux::Filterable;
use libtmux::query::{Filterable as _, QueryIteratorExt as _};

#[derive(Filterable)]
#[filterable(target = "task")]
struct Task {
    name: String,
    done: bool,
}

let values = vec![
    Task { name: "build".into(), done: false },
    Task { name: "test".into(), done: true },
];
let fields = Task::filter_fields();
let expression = fields.name.contains("ui").and(fields.done.eq(false));
let selected = values.iter().matching(&expression).collect::<Vec<_>>();
assert_eq!(selected.len(), 1);
```
