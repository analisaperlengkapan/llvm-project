source_filename = "program_address_space_last.c"
target datalayout = "P1-P0"
target triple = "x86_64-unknown-linux-gnu"

define void @f() {
  ret void
}

define void @g() addrspace(1) {
  ret void
}
