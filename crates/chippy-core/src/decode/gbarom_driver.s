@ Assemble: llvm-mc -triple=armv4t-none-eabi -filetype=obj gbarom_driver.s -o d.o
@ then llvm-objcopy -O binary --only-section=.text d.o d.bin (gbarom.rs's DRIVER).
@ Chippy's m4a driver: plays one song of a GBA game with the game's own
@ sound engine. Entered in ARM state from the ROM's first instruction.
    .syntax unified
    .arm
start:
    add     r0, pc, #1          @ the Thumb code below (pc is start+8)
    bx      r0
    .thumb
main:
    ldr     r3, init_fn
    bl      call_r3             @ m4aSoundInit
    ldr     r0, irq_vector
    adr     r1, irq
    str     r1, [r0]            @ the BIOS calls [0x03007FFC] on interrupts
    ldr     r0, io
    movs    r1, #8
    strh    r1, [r0, #4]        @ DISPSTAT: interrupt at VBlank
    ldr     r0, io_ie
    movs    r1, #1
    strh    r1, [r0]            @ IE: VBlank
    strh    r1, [r0, #8]        @ IME: on
    ldr     r0, song
    ldr     r3, select_fn
    bl      call_r3             @ m4aSongNumStart(song)
frame:
    swi     5                   @ VBlankIntrWait
    ldr     r3, main_fn
    bl      call_r3             @ m4aSoundMain
    b       frame
call_r3:
    bx      r3
    .align 2
    .arm
irq:                            @ called in ARM state, r0-r3 free
    ldr     r3, io_ie
    ldr     r1, [r3]            @ IE | IF << 16
    and     r0, r1, r1, lsr #16 @ the interrupts to serve
    push    {r0, r3, lr}
    tst     r0, #1
    beq     done
    ldr     r2, vsync_fn
    adr     lr, done
    bx      r2                  @ m4aSoundVSync
done:
    pop     {r0, r3, lr}
    strh    r0, [r3, #2]        @ acknowledge them in IF
    ldr     r3, irq_vector
    strh    r0, [r3, #-4]       @ and for IntrWait, at 0x03007FF8
    bx      lr
    .align 2
irq_vector: .word 0x03007FFC
io:         .word 0x04000000
io_ie:      .word 0x04000200
@ Filled in for each game, and the song for each track.
init_fn:    .word 0
select_fn:  .word 0
main_fn:    .word 0
vsync_fn:   .word 0
song:       .word 0
