MEMORY
{
    FLASH (rx) : ORIGIN = 0x08000000, LENGTH = 48K
    RAM (rwx)  : ORIGIN = 0x20000000, LENGTH = 32K
}

/* Boot 没有任务栈，主循环、验签和中断共用 MSP。 */
stack_size = 8K;

INCLUDE image.ld
