; ModuleID = 'typed_pointer_old_constant_edges.bc'
source_filename = "typed_pointer_old_constant_edges.bc"

@0 = external global i8

define void @1() personality ptr @4 {
  indirectbr ptr blockaddress(@1, %1), [label %phi.constexpr, label %phi.constexpr1]

phi.constexpr:                                    ; preds = %0
  %constexpr = mul i32 1, 2
  br label %1

1:                                                ; preds = %phi.constexpr
  %2 = phi i32 [ %constexpr, %phi.constexpr ]
  ret void

phi.constexpr1:                                   ; preds = %0
  %constexpr2 = or i32 1, 2
  br label %3

3:                                                ; preds = %phi.constexpr1
  %4 = phi i32 [ %constexpr2, %phi.constexpr1 ]
  ret void
}

define void @2() personality ptr @4 {
  %1 = invoke i32 (...) @4()
          to label %2 unwind label %4

phi.constexpr:                                    ; preds = %6
  %constexpr = mul i32 1, 2
  br label %2

2:                                                ; preds = %phi.constexpr, %0
  %3 = phi i32 [ 1, %0 ], [ %constexpr, %phi.constexpr ]
  ret void

4:                                                ; preds = %0
  %5 = catchswitch within none [label %6] unwind to caller

6:                                                ; preds = %4
  %7 = catchpad within %5 []
  catchret from %7 to label %phi.constexpr
}

define void @3() personality ptr @4 {
  %1 = invoke i32 (...) @4()
          to label %2 unwind label %3

2:                                                ; preds = %0
  ret void

3:                                                ; preds = %0
  %4 = cleanuppad within none []
  cleanupret from %4 unwind label %phi.constexpr

phi.constexpr:                                    ; preds = %3
  %constexpr = mul i32 1, 2
  br label %5

5:                                                ; preds = %phi.constexpr
  %6 = phi i32 [ %constexpr, %phi.constexpr ]
  %7 = cleanuppad within none []
  cleanupret from %7 unwind to caller
}

declare i32 @4(...)
