    .syntax unified
    .thumb

    /* RM0440 §5.4：FLASH_OPTR 器件地址和 SRAM_PE 位。 */
    .equ FLASH_OPTR, 0x40022020
    .equ SRAM_PARITY_DISABLED, (1 << 24)
    /* RM0440 §7.4：CSS 中断清除寄存器和 CSSC 位。 */
    .equ RCC_CICR, 0x40021020
    .equ RCC_CSSC, (1 << 8)

    .section .text.Reset_Handler,"ax",%progbits
    .global Reset_Handler
    .type Reset_Handler, %function
    .thumb_func
Reset_Handler:
    /* 先屏蔽 IRQ，待向量表和运行时就绪后由 RTOS 开启。 */
    cpsid i
    ldr r0, =FLASH_OPTR
    ldr r1, [r0]
    tst r1, #SRAM_PARITY_DISABLED
    /* ES0431 §2.2.7：开启奇偶校验须用方法 1，本板在此配置下无栈停机。 */
    beq.w platform_halt

    /* 方法 2：每个 SRAM 实例先读一次，再允许使用栈和静态存储。 */
    mov.w r0, #0x20000000
    ldr r1, [r0]
    add.w r0, r0, #0x4000
    ldr r1, [r0]
    mov.w r0, #0x10000000
    ldr r1, [r0]
    bl bsp_safe_state
    b platform_reset
    .size Reset_Handler, . - Reset_Handler
    .ltorg

    .section .text.platform_halt,"ax",%progbits
    .global platform_halt
    .type platform_halt, %function
    .thumb_func
platform_halt:
    cpsid i
    ldr r0, =stack_top
    msr msp, r0
    /* 任务调用时也放弃 PSP。两个板级钩子均不能使用 SRAM。 */
    movs r0, #0
    msr control, r0
    isb
    bl bsp_safe_state
    bl bsp_failure_led_on
    /* RM0440 §7.2.9：CSS 通过 NMI 到达此处，安全态之后清除其挂起标志。 */
    ldr r0, =RCC_CICR
    mov.w r1, #RCC_CSSC
    str r1, [r0]
    dsb
1:  b 1b
    .size platform_halt, . - platform_halt
    .ltorg

    .macro vector handler
    .weak \handler
    .thumb_set \handler, platform_halt
    .word \handler
    .endm

    .section .isr_vector,"a",%progbits
    .balign 512
    .global vector_table
    .type vector_table, %object
vector_table:
    .word stack_top
    .word Reset_Handler
    vector NMI_Handler
    vector HardFault_Handler
    vector MemManage_Handler
    vector BusFault_Handler
    vector UsageFault_Handler
    .zero 4 * 4
    vector SVC_Handler
    vector DebugMon_Handler
    .word 0
    vector PendSV_Handler
    vector SysTick_Handler

    /* 外设向量的位置取自 STM32G431 IRQn_Type，保留项填零。 */
    vector WWDG_IRQHandler
    vector PVD_PVM_IRQHandler
    vector RTC_TAMP_LSECSS_IRQHandler
    vector RTC_WKUP_IRQHandler
    vector FLASH_IRQHandler
    vector RCC_IRQHandler
    vector EXTI0_IRQHandler
    vector EXTI1_IRQHandler
    vector EXTI2_IRQHandler
    vector EXTI3_IRQHandler
    vector EXTI4_IRQHandler
    vector DMA1_Channel1_IRQHandler
    vector DMA1_Channel2_IRQHandler
    vector DMA1_Channel3_IRQHandler
    vector DMA1_Channel4_IRQHandler
    vector DMA1_Channel5_IRQHandler
    vector DMA1_Channel6_IRQHandler
    .zero 4 * 1
    vector ADC1_2_IRQHandler
    vector USB_HP_IRQHandler
    vector USB_LP_IRQHandler
    vector FDCAN1_IT0_IRQHandler
    vector FDCAN1_IT1_IRQHandler
    vector EXTI9_5_IRQHandler
    vector TIM1_BRK_TIM15_IRQHandler
    vector TIM1_UP_TIM16_IRQHandler
    vector TIM1_TRG_COM_TIM17_IRQHandler
    vector TIM1_CC_IRQHandler
    vector TIM2_IRQHandler
    vector TIM3_IRQHandler
    vector TIM4_IRQHandler
    vector I2C1_EV_IRQHandler
    vector I2C1_ER_IRQHandler
    vector I2C2_EV_IRQHandler
    vector I2C2_ER_IRQHandler
    vector SPI1_IRQHandler
    vector SPI2_IRQHandler
    vector USART1_IRQHandler
    vector USART2_IRQHandler
    vector USART3_IRQHandler
    vector EXTI15_10_IRQHandler
    vector RTC_Alarm_IRQHandler
    vector USBWakeUp_IRQHandler
    vector TIM8_BRK_IRQHandler
    vector TIM8_UP_IRQHandler
    vector TIM8_TRG_COM_IRQHandler
    vector TIM8_CC_IRQHandler
    .zero 4 * 2
    vector LPTIM1_IRQHandler
    .zero 4 * 1
    vector SPI3_IRQHandler
    vector UART4_IRQHandler
    .zero 4 * 1
    vector TIM6_DAC_IRQHandler
    vector TIM7_IRQHandler
    vector DMA2_Channel1_IRQHandler
    vector DMA2_Channel2_IRQHandler
    vector DMA2_Channel3_IRQHandler
    vector DMA2_Channel4_IRQHandler
    vector DMA2_Channel5_IRQHandler
    .zero 4 * 2
    vector UCPD1_IRQHandler
    vector COMP1_2_3_IRQHandler
    vector COMP4_IRQHandler
    .zero 4 * 9
    vector CRS_IRQHandler
    vector SAI1_IRQHandler
    .zero 4 * 4
    vector FPU_IRQHandler
    .zero 4 * 8
    vector RNG_IRQHandler
    vector LPUART1_IRQHandler
    vector I2C3_EV_IRQHandler
    vector I2C3_ER_IRQHandler
    vector DMAMUX_OVR_IRQHandler
    .zero 4 * 2
    vector DMA2_Channel6_IRQHandler
    .zero 4 * 2
    vector CORDIC_IRQHandler
    vector FMAC_IRQHandler
    .size vector_table, . - vector_table
