; A node that is written in another is made before it: when !3 turns out to
; refer to itself, it is the node that !0 has already.
!0 = !{!{!3}, !{!3}}
!3 = !{!3}
; The operands of a node are made before it, too.
!4 = !{!7, !{}}
!7 = !{!7, !{}}
!2 = !{}
!5 = !{!{!{!6}, !5}, !6}
!6 = !{!6}
!n = !{!0, !2, !3, !4, !5, !5, !6}
