MEMORY
{
    /* 跳过 0x200 字节的镜像头，配置区从 0x0801F000 开始。 */
    FLASH (rx) : ORIGIN = 0x0800C200, LENGTH = 76K - 0x200
    RAM (rwx)  : ORIGIN = 0x20000000, LENGTH = 32K
}

/* MSP 只供复位代码及异常处理使用，RTOS 任务另有独立的栈。 */
stack_size = 1K;

INCLUDE image.ld
