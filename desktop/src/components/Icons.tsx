import type { JSX, SVGProps } from "react";
import {
	Archive,
	ArrowDown,
	ArrowLeft,
	ArrowRight,
	ArrowUp,
	ArrowUpRight,
	Brain,
	Check,
	ChevronDown,
	ChevronLeft,
	ChevronRight,
	CircleAlert,
	CircleCheck,
	CircleDashed,
	CircleHelp,
	CircleQuestionMark,
	CircleX,
	Clock,
	Copy,
	Database,
	Diff,
	Download,
	Ellipsis,
	Eye,
	EyeOff,
	File,
	FileText,
	Folder,
	FolderOpen,
	FolderPlus,
	GitBranch,
	Globe,
	Image,
	Info,
	Lightbulb,
	Link,
	ListChecks,
	ListChevronsDownUp,
	ListChevronsUpDown,
	ListTree,
	Maximize2,
	MessageCirclePlus,
	Mic,
	Minimize2,
	Minus,
	Monitor,
	Moon,
	Palette,
	Pause,
	PanelLeft,
	PanelLeftClose,
	PanelLeftOpen,
	PanelRight,
	PanelRightClose,
	PanelRightOpen,
	Pencil,
	Pin,
	PinOff,
	Plug,
	Play,
	Plus,
	Pointer,
	Puzzle,
	RefreshCw,
	RotateCcw,
	Search,
	Server,
	Settings,
	ShieldAlert,
	ShieldCheck,
	SlidersHorizontal,
	Sparkles,
	Square,
	Sun,
	Terminal,
	ThumbsDown,
	ThumbsUp,
	Trash2,
	Quote,
	Upload,
	UserCog,
	Video,
	X,
	type LucideIcon,
} from "lucide-react";

/** 统一图标 props：lucide 原生 props 加一个简写的 size 语义（lucide 本身也支持 size）。 */
export type IconProps = SVGProps<SVGSVGElement> & { size?: number };

/**
 * 图标统一走 lucide 官方组件，保证描边、比例与 @lucide/icons 官网一致。
 * 所有导出名保持向后兼容（沿用历史手写图标的命名），仅替换内部实现。
 */
function wrap(Lucide: LucideIcon): (props: IconProps) => JSX.Element {
	return function WrappedIcon({ size = 16, ...props }: IconProps): JSX.Element {
		return <Lucide size={size} strokeWidth={2} aria-hidden="true" {...props} />;
	};
}

export const PlusIcon = wrap(Plus);
export const PanelIcon = wrap(PanelLeft);
export const PanelLeftCloseIcon = wrap(PanelLeftClose);
export const PanelLeftOpenIcon = wrap(PanelLeftOpen);
export const PanelRightIcon = wrap(PanelRight);
export const PanelRightCloseIcon = wrap(PanelRightClose);
export const PanelRightOpenIcon = wrap(PanelRightOpen);
export const FolderIcon = wrap(Folder);
export const FolderOpenIcon = wrap(FolderOpen);
export const FileIcon = wrap(File);
export const FileTextIcon = wrap(FileText);
export const SettingsIcon = wrap(Settings);
export const StopIcon = wrap(Square);
export const ChevronRightIcon = wrap(ChevronRight);
export const ChevronDownIcon = wrap(ChevronDown);
export const SparklesIcon = wrap(Sparkles);
export const LightbulbIcon = wrap(Lightbulb);
export const TerminalIcon = wrap(Terminal);
export const UploadIcon = wrap(Upload);
export const BranchIcon = wrap(GitBranch);
export const DownloadIcon = wrap(Download);
export const PauseIcon = wrap(Pause);
export const SearchIcon = wrap(Search);
export const XIcon = wrap(X);
export const RefreshIcon = wrap(RefreshCw);
/** 确定的警示/错误：失败提示、被拒绝、无法加载等。 */
export const CircleAlertIcon = wrap(CircleAlert);
export const CheckIcon = wrap(Check);
export const CircleCheckIcon = wrap(CircleCheck);
/** 待办（未开始）：空心圆，与 CircleCheck/CircleX 组成状态系列。 */
export const CircleDashedIcon = wrap(CircleDashed);
/** 需要用户决定：待审批、尚未做出选择。 */
export const CircleQuestionIcon = wrap(CircleQuestionMark);
export const CircleXIcon = wrap(CircleX);
export const PlayIcon = wrap(Play);
export const ClockIcon = wrap(Clock);
export const ImageIcon = wrap(Image);
export const VideoIcon = wrap(Video);
export const SlidersIcon = wrap(SlidersHorizontal);
export const ArchiveIcon = wrap(Archive);
export const TrashIcon = wrap(Trash2);
export const EyeIcon = wrap(Eye);
export const EyeOffIcon = wrap(EyeOff);
export const SunIcon = wrap(Sun);
export const MoonIcon = wrap(Moon);
export const MoreIcon = wrap(Ellipsis);
export const ListTreeIcon = wrap(ListTree);
export const ListChecksIcon = wrap(ListChecks);
export const ListChevronsDownUpIcon = wrap(ListChevronsDownUp);
export const ListChevronsUpDownIcon = wrap(ListChevronsUpDown);
export const DiffIcon = wrap(Diff);
export const FolderPlusIcon = wrap(FolderPlus);
export const GlobeIcon = wrap(Globe);
export const LinkIcon = wrap(Link);
export const MinusIcon = wrap(Minus);
export const MaximizeIcon = wrap(Square);
export const Maximize2Icon = wrap(Maximize2);
export const Minimize2Icon = wrap(Minimize2);
export const RestoreIcon = wrap(Copy);
export const ChevronLeftIcon = wrap(ChevronLeft);
export const PointerIcon = wrap(Pointer);
export const ShieldCheckIcon = wrap(ShieldCheck);
export const ShieldAlertIcon = wrap(ShieldAlert);
export const ArrowUpIcon = wrap(ArrowUp);
export const ArrowDownIcon = wrap(ArrowDown);
export const ArrowLeftIcon = wrap(ArrowLeft);
export const ArrowRightIcon = wrap(ArrowRight);
export const ArrowUpRightIcon = wrap(ArrowUpRight);
export const MessagePlusIcon = wrap(MessageCirclePlus);
export const MicIcon = wrap(Mic);
export const SlidersHorizontalIcon = wrap(SlidersHorizontal);
export const PaletteIcon = wrap(Palette);
export const UserCogIcon = wrap(UserCog);
export const BrainIcon = wrap(Brain);
export const PuzzleIcon = wrap(Puzzle);
export const PlugIcon = wrap(Plug);
export const MonitorIcon = wrap(Monitor);
export const DatabaseIcon = wrap(Database);
export const ServerIcon = wrap(Server);
export const InfoIcon = wrap(Info);
export const HelpCircleIcon = wrap(CircleHelp);
export const PencilIcon = wrap(Pencil);
export const ArchiveIcon2 = wrap(Archive);
export const PinIcon = wrap(Pin);
export const PinOffIcon = wrap(PinOff);
export const CopyIcon = wrap(Copy);
export const ThumbsUpIcon = wrap(ThumbsUp);
export const ThumbsDownIcon = wrap(ThumbsDown);
export const QuoteIcon = wrap(Quote);
export const RotateCcwIcon = wrap(RotateCcw);
