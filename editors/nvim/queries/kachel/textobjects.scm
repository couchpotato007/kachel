; Text objects (ADR 0086). `outer` is the whole node, `inner` its body; for an element the inner part is its entries.
; The names are those of nvim-treesitter-textobjects.
(function) @function.outer
(function body: (block) @function.inner)
(component) @function.outer
(component body: (block) @function.inner)
(lambda) @function.outer
(lambda body: (block) @function.inner)
(test) @function.outer
(test body: (block) @function.inner)
(element) @element.outer
(element (entries) @element.inner)
