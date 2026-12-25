#ifndef XCAN_BOARD_IO_H
#define XCAN_BOARD_IO_H

#include <stdbool.h>

/** @brief 关闭四个指示灯并配置其输出，配置终端拨杆检测输入。 */
void board_io_init(void);

/**
 * @brief 读取 PB2 原始电平，外部 R14 提供下拉。
 * @return true 表示终端开关闭合，读数未经去抖。
 */
bool board_termination_closed(void);

#endif
