; Function Attrs: denormal_fpenv(ieee)
define void @func_ieee() #0 {
  ret void
}
; Function Attrs: denormal_fpenv(preservesign)
define void @func_preservesign() #1 {
  ret void
}
; Function Attrs: denormal_fpenv(positivezero)
define void @func_positivezero() #2 {
  ret void
}
; Function Attrs: denormal_fpenv(dynamic)
define void @func_dynamic() #3 {
  ret void
}
; Function Attrs: denormal_fpenv(ieee)
define void @func_ieee_ieee() #0 {
  ret void
}
; Function Attrs: denormal_fpenv(preservesign)
define void @func_preservesign_preservesign() #1 {
  ret void
}
; Function Attrs: denormal_fpenv(positivezero)
define void @func_positivezero_positivezero() #2 {
  ret void
}
; Function Attrs: denormal_fpenv(dynamic)
define void @func_dynamic_dynamic() #3 {
  ret void
}
; Function Attrs: denormal_fpenv(ieee|preservesign)
define void @func_ieee_preservesign() #4 {
  ret void
}
; Function Attrs: denormal_fpenv(preservesign|ieee)
define void @func_preservesign_ieee() #5 {
  ret void
}
; Function Attrs: denormal_fpenv(ieee|dynamic)
define void @func_ieee_dynamic() #6 {
  ret void
}
; Function Attrs: denormal_fpenv(dynamic|ieee)
define void @func_dynamic_ieee() #7 {
  ret void
}
; Function Attrs: denormal_fpenv(ieee|positivezero)
define void @func_ieee_positivezero() #8 {
  ret void
}
; Function Attrs: denormal_fpenv(positivezero|ieee)
define void @func_positivezero_ieee() #9 {
  ret void
}
; Function Attrs: denormal_fpenv(positivezero|dynamic)
define void @func_positivezero_dynamic() #10 {
  ret void
}
; Function Attrs: denormal_fpenv(dynamic|positivezero)
define void @func_dynamic_positivezero() #11 {
  ret void
}
; Function Attrs: denormal_fpenv(preservesign|dynamic)
define void @func_attr_group0() #12 {
  ret void
}
; Function Attrs: denormal_fpenv(preservesign)
define void @func_attr_group1() #1 {
  ret void
}
; Function Attrs: denormal_fpenv(ieee)
define void @func_f32_ieee() #0 {
  ret void
}
; Function Attrs: denormal_fpenv(float: preservesign)
define void @func_f32_preservesign() #13 {
  ret void
}
; Function Attrs: denormal_fpenv(float: positivezero)
define void @func_f32_positivezero() #14 {
  ret void
}
; Function Attrs: denormal_fpenv(float: dynamic)
define void @func_f32_dynamic() #15 {
  ret void
}
; Function Attrs: denormal_fpenv(ieee)
define void @func_f32_ieee_ieee() #0 {
  ret void
}
; Function Attrs: denormal_fpenv(float: preservesign)
define void @func_f32_preservesign_preservesign() #13 {
  ret void
}
; Function Attrs: denormal_fpenv(float: positivezero)
define void @func_f32_positivezero_positivezero() #14 {
  ret void
}
; Function Attrs: denormal_fpenv(float: dynamic)
define void @func_f32_dynamic_dynamic() #15 {
  ret void
}
; Function Attrs: denormal_fpenv(float: preservesign|ieee)
define void @func_f32_preservesign_ieee() #16 {
  ret void
}
; Function Attrs: denormal_fpenv(float: dynamic|positivezero)
define void @func_f32_dynamic_positivezero() #17 {
  ret void
}
; Function Attrs: denormal_fpenv(dynamic, float: ieee)
define void @func_f64_dynamic__f32_ieee() #18 {
  ret void
}
; Function Attrs: denormal_fpenv(dynamic, float: preservesign)
define void @func_f64_dynamic__f32_preservesign() #19 {
  ret void
}
; Function Attrs: denormal_fpenv(dynamic|ieee, float: preservesign|ieee)
define void @func_f64_dynamic_ieee__f32_preservesign_ieee() #20 {
  ret void
}
attributes #0 = { denormal_fpenv(ieee) }
attributes #1 = { denormal_fpenv(preservesign) }
attributes #2 = { denormal_fpenv(positivezero) }
attributes #3 = { denormal_fpenv(dynamic) }
attributes #4 = { denormal_fpenv(ieee|preservesign) }
attributes #5 = { denormal_fpenv(preservesign|ieee) }
attributes #6 = { denormal_fpenv(ieee|dynamic) }
attributes #7 = { denormal_fpenv(dynamic|ieee) }
attributes #8 = { denormal_fpenv(ieee|positivezero) }
attributes #9 = { denormal_fpenv(positivezero|ieee) }
attributes #10 = { denormal_fpenv(positivezero|dynamic) }
attributes #11 = { denormal_fpenv(dynamic|positivezero) }
attributes #12 = { denormal_fpenv(preservesign|dynamic) }
attributes #13 = { denormal_fpenv(float: preservesign) }
attributes #14 = { denormal_fpenv(float: positivezero) }
attributes #15 = { denormal_fpenv(float: dynamic) }
attributes #16 = { denormal_fpenv(float: preservesign|ieee) }
attributes #17 = { denormal_fpenv(float: dynamic|positivezero) }
attributes #18 = { denormal_fpenv(dynamic, float: ieee) }
attributes #19 = { denormal_fpenv(dynamic, float: preservesign) }
attributes #20 = { denormal_fpenv(dynamic|ieee, float: preservesign|ieee) }
