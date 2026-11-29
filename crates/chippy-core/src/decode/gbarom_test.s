@ Assembled as gbarom_driver.s is; gbarom.rs's tests hold the bytes.
@ A GBA ROM with a stand-in for Nintendo's m4a engine: its functions start
@ the way m4a's do, so Chippy finds them, and play a square wave.
    .syntax unified
    .arm
    b       game                @ the game's own start (never reached)
    .org 0xA0
    .ascii  "M4A TEST"
    .org 0xC0
game:
    b       game
    .thumb
    .org 0x200
vsync_fn:                       @ m4aSoundVSync's start
    ldr     r0, l_info
    ldr     r0, [r0]
    ldr     r2, l_ident
    ldr     r3, [r0]
    mov     r8, r8
    mov     r8, r8
    mov     r8, r8
    bx      lr
l_info:  .word 0x03007FF0
l_ident: .word 0x68736D53
    .org 0x300
init_fn:                        @ m4aSoundInit: turns the sound on
    push    {r4-r6, lr}
    ldr     r0, l_dummy
    ldr     r0, l_io
    ldr     r1, l_x80
    strh    r1, [r0, #4]        @ SOUNDCNT_X: on
    ldr     r1, l_1177
    strh    r1, [r0, #0]        @ SOUNDCNT_L: square 1, full volume
    movs    r1, #2
    strh    r1, [r0, #2]        @ SOUNDCNT_H: PSG at 100%
    ldr     r1, l_f080
    subs    r0, #0x20
    strh    r1, [r0, #2]        @ SOUND1CNT_H: full envelope, 50% duty
    pop     {r4-r6}
    pop     {r0}
    bx      r0
    .align 2
l_io:    .word 0x04000080
l_x80:   .word 0x80
l_1177:  .word 0x1177
l_f080:  .word 0xF080
    .org 0x354
l_dummy: .word 0
    .org 0x380
main_fn:                        @ m4aSoundMain
    push    {lr}
    bl      main_body
    pop     {r0}
    bx      r0
    .org 0x3A0
select_fn:                      @ m4aSongNumStart, as m4a has it
    push    {lr}
    lsls    r0, r0, #16
    ldr     r2, l_mplays
    ldr     r1, l_songs
    lsrs    r0, r0, #13
    adds    r0, r0, r1
    ldrh    r3, [r0, #4]
    lsls    r1, r3, #1
    adds    r1, r1, r3
    lsls    r1, r1, #2
    adds    r1, r1, r2
    ldr     r2, [r1]
    ldr     r1, [r0]
    adds    r0, r2, #0
    bl      mplay_start
    pop     {r0}
    bx      r0
l_mplays: .word mplays + 0x08000000
l_songs:  .word songs + 0x08000000
    .org 0x400
mplay_start:                    @ MPlayStart(player, song): keeps the rate
    ldr     r0, [r1, #12]
    ldr     r2, l_rate2
    str     r0, [r2]
    bx      lr
    .align 2
l_rate2: .word 0x02000000
    .org 0x440
songs:
    .word   song0 + 0x08000000, 0
    .word   song1 + 0x08000000, 0
    .word   0, 0
mplays:
    .word   0x03000100, 0, 0
    .org 0x480
song0:                          @ 1 track, then the stand-in's rate
    .byte   1, 0, 0, 0
    .word   0
    .word   track0 + 0x08000000
    .word   1750                @ 440 Hz
song1:
    .byte   1, 0, 0, 0
    .word   0
    .word   track1 + 0x08000000
    .word   1899                @ 880 Hz
track0:                         @ tempo 150 bpm; loops after 2 bars of 96
    .byte   0xBB, 75
loop0:
    .byte   0xB0, 0xB0, 0xB2
    .word   loop0 + 0x08000000
track1:                         @ 2 bars, then the end
    .byte   0xBB, 75, 0xB0, 0xB0, 0xB1
    .align 2
    .org 0x500
main_body:                      @ starts the note on frame 10
    ldr     r1, l_count
    ldr     r0, [r1]
    adds    r0, #1
    str     r0, [r1]
    cmp     r0, #10
    bne     1f
    ldr     r2, l_rate
    ldr     r2, [r2]
    ldr     r3, l_trig
    orrs    r2, r3
    ldr     r3, l_sq1
    strh    r2, [r3, #4]        @ SOUND1CNT_X: the rate, and start
1:  bx      lr
    .align 2
l_count: .word 0x02000004
l_rate:  .word 0x02000000
l_trig:  .word 0x8000
l_sq1:   .word 0x04000060
