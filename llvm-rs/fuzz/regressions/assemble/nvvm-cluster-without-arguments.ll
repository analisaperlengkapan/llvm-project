declare void @llvm.nvvm.cp.async.bulk.global.to.shared.cluster()

define void @f() {
  call void @llvm.nvvm.cp.async.bulk.global.to.shared.cluster()
  ret void
}
