define i16 @strlen(ptr %s) {
  %1 = tail call i16 asm "call $1", "=r,i"(ptr addrspace(1) @strlen)
  ret i16 %1
}
