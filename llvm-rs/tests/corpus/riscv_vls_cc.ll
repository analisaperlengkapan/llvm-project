declare riscv_vls_cc(64) void @g()
declare riscv_vls_cc(128) void @h()

define riscv_vls_cc(32) void @f() {
  call riscv_vls_cc(64) void @g()
  call riscv_vls_cc(128) void @h()
  ret void
}
