    .syntax unified
    .thumb

    /* RM0440 §7.4、§9.4：本路径在 SRAM 不可用时也必须能执行。 */
    .equ RCC_AHB2ENR, 0x4002104c
    .equ GPIO_A_B_C_EN, 0x7
    .equ GPIOA_BASE, 0x48000000
    .equ GPIOB_BASE, 0x48000400
    .equ GPIOC_BASE, 0x48000800
    .equ GPIO_MODER, 0x00
    .equ GPIO_OTYPER, 0x04
    .equ GPIO_BSRR, 0x18

    .equ CAN_INJECT, 1
    .equ LED_ERROR_PIN, 1
    .equ CAN_STB, 4
    .equ CAN_ARM, 5
    .equ CAN_TX, 9

    .macro output base, pins, modes, output_modes
    ldr r3, [\base, #GPIO_MODER]
    bic r3, r3, #\modes
    orr r3, r3, #\output_modes
    str r3, [\base, #GPIO_MODER]
    ldr r3, [\base, #GPIO_OTYPER]
    bic r3, r3, #\pins
    str r3, [\base, #GPIO_OTYPER]
    .endm

    .section .text.bsp_safe_state,"ax",%progbits
    .global bsp_safe_state
    .type bsp_safe_state, %function
    .thumb_func
bsp_safe_state:
    ldr r0, =RCC_AHB2ENR
    ldr r1, [r0]
    orr r1, r1, #GPIO_A_B_C_EN
    str r1, [r0]
    ldr r1, [r0] /* 回读使能寄存器，给 GPIO 时钟留出同步时间。 */

    ldr r0, =GPIOC_BASE
    ldr r1, =GPIOA_BASE
    ldr r2, =GPIOB_BASE
    /* 原理图第 4 页：先撤 ARM 并置 STB，随后分别锁存 INJECT=0、TX=1。 */
    ldr r3, =((1 << (16 + CAN_ARM)) | (1 << CAN_STB))
    str r3, [r0, #GPIO_BSRR]
    mov.w r3, #(1 << (16 + CAN_INJECT))
    str r3, [r1, #GPIO_BSRR]
    mov.w r3, #(1 << CAN_TX)
    str r3, [r2, #GPIO_BSRR]

    /* 先把撤防和待机切换为 GPIO，再接管 INJECT 和 TX。保留其他引脚。 */
    output r0, ((1<<CAN_ARM)|(1<<CAN_STB)), ((3<<(2*CAN_ARM))|(3<<(2*CAN_STB))), ((1<<(2*CAN_ARM))|(1<<(2*CAN_STB)))
    output r1, (1<<CAN_INJECT), (3<<(2*CAN_INJECT)), (1<<(2*CAN_INJECT))
    output r2, (1<<CAN_TX), (3<<(2*CAN_TX)), (1<<(2*CAN_TX))
    dsb
    bx lr
    .size bsp_safe_state, . - bsp_safe_state
    .ltorg

    .section .text.bsp_failure_led_on,"ax",%progbits
    .global bsp_failure_led_on
    .type bsp_failure_led_on, %function
    .thumb_func
bsp_failure_led_on:
    /* 原理图第 1 页：PB1 仅连接低有效的 LED_ERROR。GPIOB 已开启。 */
    ldr r0, =GPIOB_BASE
    mov.w r3, #(1 << (16 + LED_ERROR_PIN))
    str r3, [r0, #GPIO_BSRR]
    output r0, (1<<LED_ERROR_PIN), (3<<(2*LED_ERROR_PIN)), (1<<(2*LED_ERROR_PIN))
    bx lr
    .size bsp_failure_led_on, . - bsp_failure_led_on
    .ltorg
