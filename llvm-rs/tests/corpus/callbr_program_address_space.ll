; Inline-asm callbr under a nonzero program address space.

target datalayout = "P1"

define void @jump() {
entry:
  callbr void asm sideeffect "nop", "!i"()
          to label %fallthrough [label %indirect]

fallthrough:
  ret void

indirect:
  ret void
}
