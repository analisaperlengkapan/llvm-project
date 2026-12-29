define void @f() {
  ret void
}

^0 = module: (path: "m.o", hash: (0, 0, 0, 0, 0))
^1 = gv: (name: "f", summaries: (function: (module: ^0, flags: (linkage: external, visibility: default, notEligibleToImport: 0, live: 0, dsoLocal: 0, canAutoHide: 0, importType: definition, noRenameOnPromotion: 0), insts: 1, typeIdInfo: (typeTests: (^2), typeTestAssumeVCalls: (vFuncId: (^2, offset: 16))))))
^2 = typeidCompatibleVTable: (name: "A", summary: ((offset: 16, ^1)))
^3 = blockcount: 0
