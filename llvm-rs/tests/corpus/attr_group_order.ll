; Attribute groups are numbered by first use in emitted function order.
declare void @llvm.dbg.value(metadata, metadata, metadata) #0
declare void @g() #1
define void @f() {
entry:
  call void @g() #1
  ret void
}
attributes #0 = { nounwind }
attributes #1 = { noreturn }
