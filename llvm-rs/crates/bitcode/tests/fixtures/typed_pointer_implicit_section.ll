; ModuleID = 'typed_pointer_implicit_section.bc'
source_filename = "typed_pointer_implicit_section.bc"

declare void @f0() #0 section "sec"

declare void @f1() #0 section "sec"

declare void @f2() #0 section "sec"

attributes #0 = { "k0"="v0" "k1"="v1" "k2"="v2" }
