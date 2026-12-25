    .syntax unified
    .thumb

    .section .text.Reset_Handler,"ax",%progbits
    .global Reset_Handler
    .type Reset_Handler, %function
    .thumb_func
Reset_Handler:
    /* 先屏蔽 IRQ，待向量表和运行时就绪后由 RTOS 开启。 */
    cpsid i
    b platform_reset
    .size Reset_Handler, . - Reset_Handler

    .section .text.platform_halt,"ax",%progbits
    .global platform_halt
    .type platform_halt, %function
    .thumb_func
platform_halt:
    cpsid i
1:  b 1b
    .size platform_halt, . - platform_halt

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
