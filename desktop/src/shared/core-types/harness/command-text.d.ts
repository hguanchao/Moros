/**
 * Shell 命令文本的轻量解析：切段与分词。
 *
 * 只求稳定与保守，不求覆盖全部 shell 语法。风险分级与放行作用域都只需要回答
 * 「这条命令由哪几段动作组成、每段的动词是什么」；子 shell、变量展开、heredoc
 * 一律当作普通文本，拆不出来时由调用方退回整条命令处理。
 */
/** 按引号外的 `;`、`&`、`|`、换行切段；引号字符保留下来，交给 tokenizeCommandSegment 去壳。 */
export declare function splitCommandSegments(command: string): string[];
/** 引号外按空白切 token；引号本身不进入 token。 */
export declare function tokenizeCommandSegment(segment: string): string[];
