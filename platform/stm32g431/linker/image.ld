ENTRY(Reset_Handler)

/* MSP 供复位代码及异常处理使用，RTOS 任务另有独立的栈。 */
stack_size = 1K;

SECTIONS
{
    .isr_vector ORIGIN(FLASH) :
    {
        KEEP(*(.isr_vector))
    } > FLASH

    .text :
    {
        *(.text .text.*)
        *(.rodata .rodata.*)
    } > FLASH

    .ARM.extab :
    {
        *(.ARM.extab*)
    } > FLASH

    .ARM.exidx :
    {
        *(.ARM.exidx*)
    } > FLASH

    .data : ALIGN(8)
    {
        data_start = .;
        *(.data .data.*)
        . = ALIGN(8);
        data_end = .;
    } > RAM AT > FLASH
    data_load = LOADADDR(.data);

    .bss (NOLOAD) : ALIGN(8)
    {
        bss_start = .;
        *(.bss .bss.*)
        *(COMMON)
        . = ALIGN(8);
        bss_end = .;
    } > RAM

    .stack (ORIGIN(RAM) + LENGTH(RAM) - stack_size) (NOLOAD) :
    {
        . += stack_size;
        stack_top = .;
    } > RAM
}

ASSERT((ADDR(.isr_vector) & 0x1FF) == 0, "Vector table must be aligned to 512 bytes")
ASSERT(bss_end <= ADDR(.stack), "Static RAM overlaps the main stack")
