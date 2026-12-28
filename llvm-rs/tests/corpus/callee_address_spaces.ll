; The callee of a call has the address space of the call, whatever it is.

define void @f() personality ptr null {
  call addrspace(1) void @g()
  call addrspace(1) void no_cfi @g()
  call addrspace(1) void no_cfi @h()
  call addrspace(1) void no_cfi @h()
  call addrspace(1) void null()
  call addrspace(1) void undef()
  call addrspace(1) void poison()
  invoke addrspace(1) void no_cfi @v()
          to label %done unwind label %lpad

done:
  call void dso_local_equivalent @i()
  call void dso_local_equivalent @i()
  ret void

lpad:
  %l = landingpad { ptr, i32 }
          cleanup
  resume { ptr, i32 } %l
}

@v = addrspace(1) global i32 0

declare void @g() addrspace(1)
declare void @h() addrspace(1)
declare void @i()
