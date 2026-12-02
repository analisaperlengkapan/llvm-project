declare i64 @llvm.read_register.i64(metadata)

define i64 @local_metadata_instruction(i64 %x) {
entry:
  %a = add i64 %x, 1
  %r = call i64 @llvm.read_register.i64(metadata i64 %a)
  ret i64 %r
}

define i64 @local_metadata_argument(i64 %y) {
entry:
  %r = call i64 @llvm.read_register.i64(metadata i64 %y)
  ret i64 %r
}
