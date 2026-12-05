" Syntax for the Vita source language accepted by vitac.
if exists('b:current_syntax')
  finish
endif

syntax case match
syntax keyword vitaDeclaration struct enum class impl
syntax keyword vitaDeclaration fn nextgroup=vitaFunctionName skipwhite skipnl
syntax match vitaFunctionName /[A-Za-z_][A-Za-z0-9_]*/ contained
syntax keyword vitaStatement return break continue
syntax keyword vitaType i32 i64 i128 u32 u64 usize f32 f64 f128 bool char str
syntax keyword vitaBoolean true false

syntax match vitaType /\<[A-Z][A-Za-z0-9_]*\>/
syntax match vitaModule /\<[a-z_][A-Za-z0-9_]*\ze\s*::/
syntax match vitaFunction /\<[A-Za-z_][A-Za-z0-9_]*\ze\s*(/
syntax match vitaNumber /\v<\d[0-9_]*(i(32|64|128)|u(32|64|size)?)?>/
syntax match vitaFloat /\v<\d[0-9_]*(\.\d[0-9_]*([eE][+-]?\d[0-9_]*)?|[eE][+-]?\d[0-9_]*)(f(32|64|128))?>/
syntax match vitaFloat /\v<\d[0-9_]*f(32|64|128)>/

syntax match vitaOperator /[-+*\/%=<>!&|]\|::\|\.\./
syntax match vitaMarker /[@#$]/
syntax match vitaConditional /!?\|?\|!\ze\s*{\|=>/
syntax match vitaLoop /\%(^\|[;{]\)\s*\zs\*/

syntax match vitaEscape /\\[nrt0\\'"]/ contained
syntax region vitaString start=+"+ skip=+\\.+ end=+"+ oneline contains=vitaEscape
syntax region vitaCharacter start=+'+ skip=+\\.+ end=+'+ oneline contains=vitaEscape
syntax match vitaComment +//.*+
syntax region vitaBlockComment start=+/\*+ end=+\*/+ contains=vitaBlockComment
syntax sync fromstart

highlight default link vitaDeclaration Keyword
highlight default link vitaStatement Statement
highlight default link vitaType Type
highlight default link vitaBoolean Boolean
highlight default link vitaFunction Function
highlight default link vitaFunctionName Function
highlight default link vitaModule Include
highlight default link vitaNumber Number
highlight default link vitaFloat Float
highlight default link vitaMarker PreProc
highlight default link vitaOperator Operator
highlight default link vitaConditional Conditional
highlight default link vitaLoop Repeat
highlight default link vitaEscape SpecialChar
highlight default link vitaString String
highlight default link vitaCharacter Character
highlight default link vitaComment Comment
highlight default link vitaBlockComment Comment

let b:current_syntax = 'vita'
