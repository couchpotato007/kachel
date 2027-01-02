; Highlights of Kachel. The names of the captures are those of Neovim (`:h treesitter-highlight-groups`). When several patterns
; match a node, the last one wins, so the general patterns come first.

; Names
(identifier) @variable
(type_identifier) @constructor
(field_identifier) @variable.member
(wildcard) @character.special

; Comments
(comment) @comment @spell
(doc_comment) @comment.documentation @spell

; Declarations
(function name: (_) @function)
(component name: (_) @tag)
(constant name: (_) @constant)
(import alias: (_) @module)
(import path: (string) @string.special.path)
(parameter name: (_) @variable.parameter)
(prop name: (_) @variable.parameter)
(type_alias name: (_) @type.definition)
(enum name: (_) @type.definition)
(variant_field name: (_) @variable.parameter)

; Types
(primitive_type) @type.builtin
(type_variable (identifier) @type)
(type_parameters (_) @type)
(record_type row: (identifier) @type)
(constraint class: (identifier) @type.qualifier variable: (identifier) @type)
(named_type name: (type_identifier) @type)
(named_type package: (identifier) @module)

; Calls
(call function: (identifier) @function.call)
(call function: (member field: (field_identifier) @function.call))
(pipe stage: (identifier) @function.call)
(pipe stage: (member field: (field_identifier) @function.call))

; Elements: the element and its properties
(qualified package: (identifier) @module)
(element name: (type_identifier) @tag)
(element name: (qualified name: (type_identifier) @tag))
(property_identifier) @property

; Literals
(string) @string
(escape_sequence) @string.escape
(integer) @number
(length) @number
(duration) @number
(float) @number.float
(color) @string.special
(boolean) @boolean
; The code of an interpolation is code, not text.
(interpolation "{" @punctuation.special "}" @punctuation.special)

; Keywords
["let" "var" "type" "enum" "where" "with" "as" "in" "do" "end" "then" "key" "component" "state" "derived" "test"] @keyword
"fn" @keyword.function
"import" @keyword.import
(visibility) @keyword.modifier
["if" "elseif" "else" "match"] @keyword.conditional
["while" "for" (break_statement) (continue_statement)] @keyword.repeat
"return" @keyword.return
"try" @keyword.exception
["and" "or" "not"] @keyword.operator

; Operators and punctuation
["=" "+=" "-=" "*=" "/=" "==" "!=" "<" "<=" ">" ">=" "+" "-" "*" "/" "%" ".." "|>" "=>" "->" "~" "|"] @operator
["," "." ":" ";"] @punctuation.delimiter
["(" ")" "[" "]"] @punctuation.bracket
(record ["{" "}"] @punctuation.bracket)
(record_update ["{" "}"] @punctuation.bracket)
(record_pattern ["{" "}"] @punctuation.bracket)
(record_type ["{" "}"] @punctuation.bracket)
(props ["{" "}"] @punctuation.bracket)
(element ["{" "}"] @punctuation.bracket)
