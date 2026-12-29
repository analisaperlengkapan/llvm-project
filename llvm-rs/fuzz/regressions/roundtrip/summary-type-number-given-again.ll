@v = global i32 0
@w = global i32 0
define void @f() {
  ret void
}
^0 = module: (path: "m.o", hash: (0, 0, 0, 0, 0))
^1 = gv: (name: "v", summaries: (variable: (module: ^0, flags: (linkage: external, visibility: default, notEligibleToImport: 0, live: 0, dsoLocal: 0, canAutoHide: 0, importType: definition, noRenameOnPromotion: 0), varFlags: (readonly: 0, writeonly: 0, constant: 0, vcall_visibility: 0))))
^2 = gv: (name: "w", summaries: (variable: (module: ^0, flags: (linkage: external, visibility: default, notEligibleToImport: 0, live: 0, dsoLocal: 0, canAutoHide: 0, importType: definition, noRenameOnPromotion: 0), varFlags: (readonly: 0, writeonly: 0, constant: 0, vcall_visibility: 0))))
^8 = typeidCompatibleVTable: (name: "A", summary: ((offset: 16, ^1)))
^4 = gv: (name: "f", summaries: (function: (module: ^0, flags: (linkage: external, visibility: default, notEligibleToImport: 0, live: 0, dsoLocal: 0, canAutoHide: 0, importType: definition, noRenameOnPromotion: 0), insts: 1, typeIdInfo: (typeTests: (^8)))))
^8 = typeidCompatibleVTable: (name: "B", summary: ((offset: 16, ^2)))
^20 = blockcount: 0
