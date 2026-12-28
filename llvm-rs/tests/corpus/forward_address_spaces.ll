; Uses of global values before their definition, in several address spaces.

@table = addrspace(2) global [3 x ptr addrspace(1)] [ptr addrspace(1) @later, ptr addrspace(1) @fn1, ptr addrspace(1) @self]
@self = addrspace(1) global ptr addrspace(1) @self
@equiv = global ptr dso_local_equivalent @fn0
@no_cfi = global ptr no_cfi @fn0

define void @user() personality ptr addrspace(1) @fn1 {
  call addrspace(1) void @fn1()
  call void @fn0()
  call void dso_local_equivalent @fn0()
  %a = load i8, ptr addrspace(1) @later, align 1
  store ptr addrspace(3) @0, ptr addrspace(3) @1, align 8
  ret void
}

define ptr addrspace(4) @recursive() addrspace(4) {
  %a = call addrspace(4) ptr addrspace(4) @recursive()
  ret ptr addrspace(4) @recursive
}

@later = addrspace(1) global i8 0
@0 = addrspace(3) global i8 0
@1 = addrspace(3) global ptr addrspace(3) null
@alias = alias void (), ptr addrspace(1) @fn1

define void @fn1() addrspace(1) {
  call addrspace(1) void dso_local_equivalent @alias()
  ret void
}

declare void @fn0()
