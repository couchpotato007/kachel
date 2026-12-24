/// <reference types="tree-sitter-cli/dsl" />
// The grammar of Kachel for editors (ADR 0086): highlighting, indentation, folding and
// text objects. The compiler has its own parser (`crates/kachel-syntax`); the test
// `crates/kachel-cli/tests/grammar.rs` keeps the two together. Where the parser gives
// an error of its own (a `var` outside a function, a float as a pattern), this grammar
// is more generous.

// Binding strength, lowest first (SPEC 4).
const PREC = { motion: 1, pipe: 2, or: 3, and: 4, compare: 5, concat: 6, add: 7, multiply: 8, unary: 9, postfix: 10 }

/// `item, item, ...` with an optional comma at the end; may be empty.
const list = item => optional(seq(item, repeat(seq(',', item)), optional(',')))

module.exports = grammar({
  name: 'kachel',

  word: $ => $.identifier,

  // A keyword is never a name, so `math.` before an `end` leaves the `end` to its block.
  reserved: {
    global: _ => [
      'let', 'var', 'fn', 'return', 'if', 'then', 'elseif', 'else', 'end', 'while', 'for',
      'in', 'do', 'break', 'continue', 'match', 'with', 'type', 'enum', 'pub', 'local',
      'import', 'as', 'and', 'or', 'not', 'true', 'false', 'try', 'test', 'where',
      'component', 'state', 'derived', 'key',
    ],
  },

  extras: $ => [/\s/, $.comment, $.doc_comment],

  // A `(`, a `[` or a `-` that starts a line begins a new statement or arm (ADR 0013).
  // The scanner gives these three tokens only when the token stands on the line of the
  // one before it.
  externals: $ => [$._call_open, $._index_open, $._minus, $._error_sentinel],

  supertypes: $ => [$._expression, $._pattern, $._type, $._item],

  rules: {
    source_file: $ => repeat($._item),

    comment: _ => token(/--[^\n]*/),
    doc_comment: _ => token(prec(1, /---[^\n]*/)),

    // Names. A name with an upper-case letter is a type, a variant, a component or an element.
    identifier: _ => /[a-z_][A-Za-z0-9_]*/,
    type_identifier: _ => /[A-Z][A-Za-z0-9_]*/,
    _name: $ => choice($.identifier, $.type_identifier),
    _field_name: $ => choice(
      alias($.identifier, $.field_identifier), alias($.type_identifier, $.field_identifier),
    ),

    // Items.
    _item: $ => choice(
      $.import, $.function, $.component, $.constant, $.package_state, $.type_alias, $.enum, $.test,
    ),

    visibility: _ => choice('pub', 'local'),

    import: $ => prec.right(seq(
      'import', field('path', $.string), optional(seq('as', field('alias', $._name))),
    )),

    function: $ => seq(
      optional($.visibility), 'fn', field('name', $._name),
      field('parameters', $.parameters),
      optional(seq(':', field('result', $._type))),
      optional($.where_clause),
      field('body', optional($.block)),
      'end',
    ),

    component: $ => seq(
      optional($.visibility), 'component', field('name', $._name),
      field('parameters', $.props),
      field('body', optional($.block)),
      'end',
    ),

    props: $ => seq('(', optional(seq('{', list($.prop), '}', optional(seq(':', field('type', $._type))))), ')'),
    prop: $ => seq(field('name', $._name), optional(seq('=', field('default', $._expression)))),

    constant: $ => seq(
      optional($.visibility), 'let', field('name', $.identifier),
      optional(seq(':', field('type', $._type))), optional($._value),
    ),

    // `state` and `derived` at the top level (ADR 0090).
    package_state: $ => seq(
      optional($.visibility), field('kind', choice('state', 'derived')), field('name', $.identifier),
      optional(seq(':', field('type', $._type))), optional($._value),
    ),

    type_alias: $ => seq(
      optional($.visibility), 'type', field('name', $.type_identifier),
      optional($.type_parameters), '=', field('type', $._type),
    ),

    enum: $ => seq(
      optional($.visibility), 'enum', field('name', $.type_identifier),
      optional($.type_parameters), repeat1($.variant), 'end',
    ),
    variant: $ => seq(field('name', $.type_identifier), optional(seq('(', list($.variant_field), ')'))),
    variant_field: $ => seq(optional(seq(field('name', $._name), ':')), field('type', $._type)),
    type_parameters: $ => seq('[', list($._name), ']'),

    test: $ => seq('test', field('name', $.string), field('body', optional($.block)), 'end'),

    parameters: $ => seq('(', list($.parameter), ')'),
    parameter: $ => seq(field('name', $._name), optional(seq(':', field('type', $._type)))),

    where_clause: $ => prec.right(seq('where', $.constraint, repeat(seq(',', $.constraint)))),
    constraint: $ => seq(field('class', $.identifier), field('variable', $.identifier)),

    // Types.
    _type: $ => choice(
      $.type_variable, $.primitive_type, $.named_type, $.unit_type, $.tuple_type, $.record_type,
      $.array_type, $.function_type,
    ),
    primitive_type: _ => choice('int', 'float', 'bool', 'string'),
    type_variable: $ => $.identifier,
    named_type: $ => prec.right(seq(
      optional(seq(field('package', $.identifier), '.')), field('name', $.type_identifier),
      optional(seq('[', list($._type), ']')),
    )),
    unit_type: _ => seq('(', ')'),
    tuple_type: $ => seq('(', $._type, ',', list($._type), ')'),
    record_type: $ => seq(
      '{', list($.type_field), optional(seq('|', field('row', $.identifier))), '}',
    ),
    type_field: $ => seq(field('name', $._field_name), ':', field('type', $._type)),
    array_type: $ => seq('[', $._type, ']'),
    function_type: $ => prec.right(seq(
      'fn', '(', list($._type), ')', '->', field('result', $._type),
    )),

    // Patterns.
    _pattern: $ => choice(
      $.wildcard, $.binding, $.variant_pattern, $.tuple_pattern, $.record_pattern,
      $.literal_pattern,
    ),
    wildcard: _ => '_',
    binding: $ => $.identifier,
    variant_pattern: $ => prec.right(seq(
      optional(seq(field('qualifier', $._name), '.')), field('name', $.type_identifier),
      optional(seq('(', list($._pattern), ')')),
    )),
    tuple_pattern: $ => seq('(', $._pattern, ',', list($._pattern), ')'),
    record_pattern: $ => seq('{', list($.field_pattern), '}'),
    field_pattern: $ => seq(
      field('name', $._field_name), optional(seq('=', field('pattern', $._pattern))),
    ),
    literal_pattern: $ => choice(seq(optional('-'), $.integer), $.string, $.boolean),

    // Statements. Nothing separates them; a `;` may.
    block: $ => repeat1(choice($._statement, ';')),
    _statement: $ => choice(
      $.let_statement, $.var_statement, $.reactive_statement, $.assignment, $.return_statement,
      $.break_statement, $.continue_statement, $._expression,
    ),
    // The value of a declaration may be missing: `let x` is written on the way to `let x = 1`, and without this rule
    // the recovery would swallow the item below.
    _value: $ => seq('=', field('value', $._expression)),
    let_statement: $ => seq(
      'let', field('pattern', $._pattern), optional(seq(':', field('type', $._type))),
      optional($._value),
    ),
    var_statement: $ => seq(
      'var', field('name', $._name), optional(seq(':', field('type', $._type))),
      optional($._value),
    ),
    reactive_statement: $ => seq(
      field('kind', choice('state', 'derived')), field('name', $._name),
      optional(seq(':', field('type', $._type))), optional($._value),
    ),
    assignment: $ => seq(
      field('target', $._expression),
      field('operator', choice('=', '+=', '-=', '*=', '/=')),
      field('value', $._expression),
    ),
    return_statement: $ => prec.right(seq('return', optional($._expression))),
    break_statement: _ => 'break',
    continue_statement: _ => 'continue',

    // Expressions.
    _expression: $ => choice(
      $.identifier, $.type_identifier, $.integer, $.float, $.length, $.duration, $.color,
      $.string, $.boolean, $.unit, $.parenthesized, $.tuple, $.array, $.record, $.record_update,
      $.element, $.lambda, $.member, $.qualified, $.index, $.call, $.unary, $.binary, $.motion,
      $.pipe, $.if, $.match, $.while, $.for, $.do,
    ),

    motion: $ => prec.left(PREC.motion, seq(
      field('value', $._expression), '~', field('motion', $._expression),
    )),
    pipe: $ => prec.left(PREC.pipe, seq(
      field('value', $._expression), '|>', field('stage', $._expression),
    )),
    binary: $ => {
      const left = [
        [PREC.or, 'or'], [PREC.and, 'and'],
        [PREC.compare, choice('==', '!=', '<', '<=', '>', '>=')],
        [PREC.add, choice('+', alias($._minus, '-'))], [PREC.multiply, choice('*', '/', '%')],
      ]
      const rule = operator => seq(
        field('left', $._expression), field('operator', operator), field('right', $._expression),
      )
      return choice(
        ...left.map(([strength, operator]) => prec.left(strength, rule(operator))),
        prec.right(PREC.concat, rule('..')),
      )
    },
    unary: $ => prec(PREC.unary, seq(
      field('operator', choice('-', 'not', 'try')), field('operand', $._expression),
    )),

    member: $ => prec(PREC.postfix, seq(
      field('object', $._expression), '.', field('field', alias($.identifier, $.field_identifier)),
    )),
    // `a.B` is a name of a package: a variant, or with a `{` after it an element.
    qualified: $ => prec(PREC.postfix, seq(
      field('package', $._expression), '.', field('name', $.type_identifier),
    )),
    index: $ => prec(PREC.postfix, seq(
      field('object', $._expression), alias($._index_open, '['), field('index', $._expression), ']',
    )),
    call: $ => prec(PREC.postfix, seq(field('function', $._expression), field('arguments', $.arguments))),
    arguments: $ => seq(alias($._call_open, '('), list($._expression), ')'),

    unit: _ => seq('(', ')'),
    parenthesized: $ => seq('(', $._expression, ')'),
    tuple: $ => seq('(', $._expression, ',', list($._expression), ')'),
    array: $ => seq('[', list($._expression), ']'),

    record: $ => seq('{', list($.field), '}'),
    record_update: $ => seq('{', field('base', $._expression), 'with', list($.field), '}'),
    field: $ => seq(field('name', $._field_name), optional(seq('=', field('value', $._expression)))),

    lambda: $ => seq(
      'fn', field('parameters', $.parameters), optional(seq(':', field('result', $._type))),
      field('body', optional($.block)), 'end',
    ),

    if: $ => seq(
      'if', field('condition', $._expression), 'then', field('body', optional($.block)),
      repeat($.elseif_clause), optional($.else_clause), 'end',
    ),
    elseif_clause: $ => seq(
      'elseif', field('condition', $._expression), 'then', field('body', optional($.block)),
    ),
    else_clause: $ => seq('else', field('body', optional($.block))),

    match: $ => seq('match', field('value', $._expression), repeat1($.arm), 'end'),
    arm: $ => seq(
      field('pattern', $._pattern), optional(seq('if', field('guard', $._expression))),
      '=>', field('body', $._expression),
    ),
    while: $ => seq(
      'while', field('condition', $._expression), 'do', field('body', optional($.block)), 'end',
    ),
    for: $ => seq(
      'for', field('pattern', $._pattern), 'in', field('value', $._expression),
      'do', field('body', optional($.block)), 'end',
    ),
    do: $ => seq('do', field('body', optional($.block)), 'end'),

    // Elements: properties, children, and control flow whose branches are entries too.
    element: $ => prec(PREC.postfix + 1, seq(
      field('name', choice($.type_identifier, $.qualified)), '{', optional($.entries), '}',
    )),
    entries: $ => seq($._entry, repeat(seq(',', $._entry)), optional(',')),
    _entry: $ => choice($.property, $._nested_entry),
    // Inside `if`, `for` and `match` a property is not allowed (E0113), so `a = 1` there
    // is an assignment in a plain block.
    _nested_entries: $ => seq(
      $._nested_entry, repeat(seq(',', $._nested_entry)), optional(','),
    ),
    _nested_entry: $ => choice(
      alias($.element_if, $.if), alias($.element_match, $.match), alias($.element_for, $.for),
      prec(1, $._expression),
    ),
    property: $ => seq(
      field('name', choice(
        alias($.identifier, $.property_identifier), alias($.type_identifier, $.property_identifier),
      )),
      '=', field('value', $._expression),
    ),
    element_if: $ => prec(1, seq(
      'if', field('condition', $._expression), 'then',
      optional(alias($._nested_entries, $.entries)),
      repeat(alias($.element_elseif, $.elseif_clause)),
      optional(alias($.element_else, $.else_clause)), 'end',
    )),
    element_elseif: $ => prec(1, seq(
      'elseif', field('condition', $._expression), 'then',
      optional(alias($._nested_entries, $.entries)),
    )),
    element_else: $ => prec(1, seq('else', optional(alias($._nested_entries, $.entries)))),
    element_match: $ => prec(1, seq(
      'match', field('value', $._expression), repeat1(alias($.element_arm, $.arm)), 'end',
    )),
    element_arm: $ => prec(1, seq(
      field('pattern', $._pattern), optional(seq('if', field('guard', $._expression))),
      '=>', field('body', $._nested_entry),
    )),
    element_for: $ => prec(1, seq(
      'for', field('pattern', $._pattern), 'in', field('value', $._expression),
      'key', field('key', $._expression),
      'do', optional(alias($._nested_entries, $.entries)), 'end',
    )),

    // Literals. A float has a digit after its dot, so `1..2` is a concatenation.
    integer: _ => token(choice(/\d[\d_]*/, /0x[0-9a-fA-F_]+/, /0b[01_]+/)),
    float: _ => token(choice(
      /\d[\d_]*\.\d[\d_]*([eE][+-]?\d[\d_]*)?/, /\d[\d_]*[eE][+-]?\d[\d_]*/,
    )),
    length: _ => token(/\d[\d_]*(\.\d[\d_]*)?([eE][+-]?\d[\d_]*)?px/),
    duration: _ => token(/\d[\d_]*(\.\d[\d_]*)?([eE][+-]?\d[\d_]*)?m?s/),
    color: _ => token(/#([0-9a-fA-F]{6}|[0-9a-fA-F]{8})/),
    boolean: _ => choice('true', 'false'),

    string: $ => seq(
      '"', repeat(choice($.string_content, $.escape_sequence, $.interpolation)),
      token.immediate('"'),
    ),
    string_content: _ => token.immediate(prec(2, /[^"\\{\n]+/)),
    escape_sequence: _ => token.immediate(prec(2, /\\([nt\\"{]|u\{[0-9a-fA-F]{1,6}\})/)),
    interpolation: $ => seq(token.immediate('{'), field('value', $._expression), '}'),
  },
})
