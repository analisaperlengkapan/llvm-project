define void @f() {
  ret void
}
define void @"\01f"() {
  ret void
}
^0 = module: (path: "m.o", hash: (0, 0, 0, 0, 0))
^1 = gv: (guid: 123)
^2 = gv: (name: "f", summaries: (function: (module: ^0, flags: (linkage: external, visibility: default, notEligibleToImport: 0, live: 0, dsoLocal: 0, canAutoHide: 0, importType: definition, noRenameOnPromotion: 0), insts: 1, calls: ((callee: ^1)), refs: (^2))))
