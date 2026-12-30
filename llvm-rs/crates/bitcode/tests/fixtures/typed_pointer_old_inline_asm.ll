; ModuleID = 'typed_pointer_old_inline_asm.bc'
source_filename = "typed_pointer_old_inline_asm.bc"

define void @0() {
  call void asm sideeffect "nop", ""()
  call void asm alignstack "nop", ""()
  call void asm alignstack "nop", ""()
  call void asm sideeffect "nop", ""()
  call void asm sideeffect alignstack inteldialect "nop", ""()
  call void asm sideeffect "nop", ""()
  call void asm sideeffect alignstack inteldialect unwind "nop", ""()
  ret void
}
