@g = global i32 0
define void @f() {
  store ptr getelementptr (i8, ptr @g, i64 1), ptr null
  store ptr getelementptr (i8, ptr @g, i64 1), ptr null
  ret void
}
!n = !{!0}
!0 = !{!"uselistorder"}
