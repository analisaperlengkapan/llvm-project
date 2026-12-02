source_filename = "alias_address_space.c"
target datalayout = "P1"
target triple = "x86_64-unknown-linux-gnu"

define void @f() addrspace(1) {
  ret void
}

@a = alias void (), ptr addrspace(1) @f
@d = global ptr addrspace(1) dso_local_equivalent @f

define void @caller() {
  call addrspace(1) void @a()
  call addrspace(1) void dso_local_equivalent @a()
  ret void
}
