/* 只供电脑端测试：让 x86 汇编器接受 MCUboot 死循环中的 Arm b 指令。 */
__asm__(".macro b target\n jmp \\target\n.endm");
