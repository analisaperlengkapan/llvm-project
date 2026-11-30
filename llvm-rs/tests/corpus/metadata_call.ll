; Metadata call arguments must keep their exact values and IDs.
declare i1 @llvm.type.test(ptr, metadata)

define i1 @f(ptr %p) {
entry:
  %a = call i1 @llvm.type.test(ptr %p, metadata !"vtable1")
  %b = call i1 @llvm.type.test(ptr %p, metadata !"vtable2")
  %c = and i1 %a, %b
  ret i1 %c
}
