; ModuleID = 'typed_pointer_inline_asm_elementtype.bc'
source_filename = "typed_pointer_inline_asm_elementtype.bc"

define void @0(ptr %0, ptr %1) {
  call void asm sideeffect "", "=*m,=*m"(ptr elementtype(i32) %0, ptr elementtype(i8) %1)
  call void asm sideeffect "", "=*m,=*m"(ptr elementtype(i8) %1, ptr elementtype(i32) %0)
  %3 = call i32 asm sideeffect "", "=r,*m"(ptr elementtype(i32) %0)
  ret void
}
