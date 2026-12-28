#ifndef XCAN_LAUNCH_H
#define XCAN_LAUNCH_H

#include <stdint.h>

/**
 * @brief 从 Boot 跳转到已通过校验的镜像，不返回。
 *
 * 调用前须已恢复复位时钟、停用自己开启的外设，并启动看门狗。
 * GPIO 保持不动：复位它们会短暂释放收发器待机与注入控制引脚。
 *
 * @param vector_table 镜像向量表地址，须按 512 字节对齐。
 */
_Noreturn void platform_launch(uint32_t vector_table);

/**
 * @brief 忙等指定时间。占用 SysTick，仅供没有调度器的 Boot 使用。
 * @param duration_ms 毫秒数。
 */
void platform_delay_ms(uint32_t duration_ms);

#endif
