; Equal nodes are one node, also in a cycle and also when what makes them equal
; comes after them.

!same = !{!0, !1, !2, !3, !4, !5}
!self = !{!10, !11, !12, !13, !14}
!generic = !{!20, !21, !22, !23}
!twice = !{!30, !31, !32, !33}
!apart = !{!40, !41, !42, !43}

; !2 is !0, and so !3 is !1, and !5 is !4.
!0 = !{!1, !DIExpression(DW_OP_deref)}
!1 = !{!0}
!2 = !{!1, !DIExpression( DW_OP_deref )}
!3 = !{!2}
!4 = !{!3, !0}
!5 = !{!1, !2}

; A node that has itself as an operand is distinct from then on.
!10 = !{!10}
!11 = !{!10}
!12 = !{!12}
!13 = !{!12, !11}
!14 = !{!10}

!20 = !GenericDINode(tag: DW_TAG_member, operands: {!20})
!21 = !GenericDINode(tag: DW_TAG_member, operands: {!20})
!22 = !GenericDINode(tag: DW_TAG_member, operands: {!20})
!23 = !GenericDINode(tag: DW_TAG_member, operands: {!21, !22, !23})

; Tuples of equal debug nodes, and debug nodes with such tuples.
!30 = !GenericDINode(tag: DW_TAG_member, operands: {!34})
!31 = !GenericDINode(tag: DW_TAG_member, operands: {!35})
!32 = !{!30, null, !36}
!33 = !{!31, null, !37}
!34 = !{!36}
!35 = !{!37}
!36 = !DISubrange(count: 5)
!37 = !DISubrange(count: 5)

; Two cycles of one shape stay two.
!40 = !{!41}
!41 = !{!40}
!42 = !{!43}
!43 = !{!42}
