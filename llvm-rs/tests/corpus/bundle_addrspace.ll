declare void @g()
define void @f() {
  call void @g() [ "tag"(ptr addrspace(1) @later) ]
  ret void
}
declare void @later() addrspace(1)
