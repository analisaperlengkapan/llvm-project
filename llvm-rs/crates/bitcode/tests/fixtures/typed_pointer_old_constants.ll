; ModuleID = 'llvm-rs/crates/bitcode/tests/fixtures/typed_pointer_old_constants.bc'
source_filename = "llvm-rs/crates/bitcode/tests/fixtures/typed_pointer_old_constants.bc"

@0 = external global i8

define <2 x i32> @1() {
  %constexpr = mul nsw i32 1, 2
  %constexpr1 = add i32 %constexpr, 1
  %constexpr.ins = insertelement <2 x i32> poison, i32 %constexpr, i32 0
  %constexpr.ins2 = insertelement <2 x i32> %constexpr.ins, i32 %constexpr1, i32 1
  ret <2 x i32> %constexpr.ins2
}

define { i32, ptr } @2() {
  %constexpr = mul nsw i32 1, 2
  %constexpr.ins = insertvalue { i32, ptr } poison, i32 %constexpr, 0
  %constexpr.ins1 = insertvalue { i32, ptr } %constexpr.ins, ptr @0, 1
  ret { i32, ptr } %constexpr.ins1
}

define [2 x i32] @3() {
  %constexpr = mul nsw i32 1, 2
  %constexpr.ins = insertvalue [2 x i32] poison, i32 1, 0
  %constexpr.ins1 = insertvalue [2 x i32] %constexpr.ins, i32 %constexpr, 1
  ret [2 x i32] %constexpr.ins1
}

define i32 @4() {
  %constexpr = or i32 1, 2
  ret i32 %constexpr
}

define <2 x float> @5() {
  %constexpr = fadd <2 x float> splat (float 1.000000e+00), splat (float 1.000000e+00)
  ret <2 x float> %constexpr
}

define <2 x ptr> @6() {
  ret <2 x ptr> <ptr @0, ptr @0>
}

define <2 x ptr> @7() {
  ret <2 x ptr> getelementptr inbounds (i8, <2 x ptr> <ptr @0, ptr @0>, <2 x i64> splat (i64 1))
}

define <2 x ptr> @8() {
  %constexpr = getelementptr <vscale x 2 x i64>, <2 x ptr> <ptr @0, ptr @0>, i64 1
  ret <2 x ptr> %constexpr
}

define i64 @9() {
  ret i64 0
}

define i1 @10() {
  %constexpr = fcmp false float 1.000000e+00, 1.000000e+00
  ret i1 %constexpr
}

define i1 @11() {
  %constexpr = fcmp oeq float 1.000000e+00, 1.000000e+00
  ret i1 %constexpr
}

define i1 @12() {
  %constexpr = fcmp ogt float 1.000000e+00, 1.000000e+00
  ret i1 %constexpr
}

define i1 @13() {
  %constexpr = fcmp oge float 1.000000e+00, 1.000000e+00
  ret i1 %constexpr
}

define i1 @14() {
  %constexpr = fcmp olt float 1.000000e+00, 1.000000e+00
  ret i1 %constexpr
}

define i1 @15() {
  %constexpr = fcmp ole float 1.000000e+00, 1.000000e+00
  ret i1 %constexpr
}

define i1 @16() {
  %constexpr = fcmp one float 1.000000e+00, 1.000000e+00
  ret i1 %constexpr
}

define i1 @17() {
  %constexpr = fcmp ord float 1.000000e+00, 1.000000e+00
  ret i1 %constexpr
}

define i1 @18() {
  %constexpr = fcmp uno float 1.000000e+00, 1.000000e+00
  ret i1 %constexpr
}

define i1 @19() {
  %constexpr = fcmp ueq float 1.000000e+00, 1.000000e+00
  ret i1 %constexpr
}

define i1 @20() {
  %constexpr = fcmp ugt float 1.000000e+00, 1.000000e+00
  ret i1 %constexpr
}

define i1 @21() {
  %constexpr = fcmp uge float 1.000000e+00, 1.000000e+00
  ret i1 %constexpr
}

define i1 @22() {
  %constexpr = fcmp ult float 1.000000e+00, 1.000000e+00
  ret i1 %constexpr
}

define i1 @23() {
  %constexpr = fcmp ule float 1.000000e+00, 1.000000e+00
  ret i1 %constexpr
}

define i1 @24() {
  %constexpr = fcmp une float 1.000000e+00, 1.000000e+00
  ret i1 %constexpr
}

define i1 @25() {
  %constexpr = fcmp true float 1.000000e+00, 1.000000e+00
  ret i1 %constexpr
}

define <2 x i32> @26() {
  ret <2 x i32> zeroinitializer
}

!n = !{!0}

!0 = !{i32 poison}
