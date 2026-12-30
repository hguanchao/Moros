import { useEffect, useRef, type JSX } from "react";

/** 运行状态行使用的点阵 Orb 状态（手写 Canvas 2D 粒子，无第三方依赖）。 */
export type ThinkingOrbState =
	"working" | "searching" | "solving" | "listening" | "connecting" | "weaving" | "composing" | "breathing";

const TAU = Math.PI * 2;
const GOLDEN = Math.PI * (3 - Math.sqrt(5));
const CAM_D = 3.6;
const ALPHA_BUCKETS = 10;
const FALLBACK_RGB: readonly [number, number, number] = [150, 155, 167];

type Vec3 = readonly [number, number, number];
/** [x, y, z, alphaMul, sizeMul]，坐标为归一化球面（半径约 1）。 */
type OrbPoint = readonly [number, number, number, number?, number?];

function fibSphere(n: number): Vec3[] {
	const pts: Vec3[] = [];
	for (let i = 0; i < n; i += 1) {
		const y = 1 - ((i + 0.5) / n) * 2;
		const r = Math.sqrt(Math.max(0, 1 - y * y));
		const th = i * GOLDEN;
		pts.push([Math.cos(th) * r, y, Math.sin(th) * r]);
	}
	return pts;
}

function rotateY(v: Vec3, angle: number): Vec3 {
	const c = Math.cos(angle);
	const s = Math.sin(angle);
	return [v[0] * c + v[2] * s, v[1], -v[0] * s + v[2] * c];
}

/** Working：旋转点阵球 + 扫过的亮子午线。 */
function buildWorking(t: number): OrbPoint[] {
	const base = fibSphere(210);
	const out: OrbPoint[] = [];
	const ay = t * 0.55;
	const ax = -0.36 + 0.07 * Math.sin(t * 0.6);
	const cy = Math.cos(ay);
	const sy = Math.sin(ay);
	const cx = Math.cos(ax);
	const sx = Math.sin(ax);
	for (const p of base) {
		const wob = 1 + 0.028 * Math.sin(t * 1.7 + p[1] * 2.6);
		const x = p[0] * wob;
		const y = p[1] * wob;
		const z = p[2] * wob;
		const x1 = x * cy + z * sy;
		const z1 = -x * sy + z * cy;
		const y2 = y * cx - z1 * sx;
		const z2 = y * sx + z1 * cx;
		const lon = Math.atan2(z2, x1);
		const band = Math.pow(0.5 + 0.5 * Math.cos(lon - t * 1.8), 6);
		out.push([x1, y2, z2, 0.62 + 1.75 * band, 1]);
	}
	return out;
}

/** Searching：倾斜的螺旋星系盘 + 雷达扫掠高亮 + 扩散波纹。 */
function buildSearching(t: number): OrbPoint[] {
	const arms = 3;
	const per = 74;
	const out: OrbPoint[] = [];
	const ax = 1.02;
	const ay = 0.22 * Math.sin(t * 0.6);
	const cx = Math.cos(ax);
	const sx = Math.sin(ax);
	const cy = Math.cos(ay);
	const sy = Math.sin(ay);
	for (let a = 0; a < arms; a += 1) {
		for (let k = 0; k < per; k += 1) {
			const r = (k + 0.7) / per;
			const th = (a * TAU) / arms + r * 4.2 + t * 0.4;
			const sweep = Math.pow(0.5 + 0.5 * Math.cos(th - t * 2.2 - r * 1.6), 4);
			const ripple = 0.05 * Math.sin(r * 11 - t * 2.8) * r;
			const x = Math.cos(th) * r * 1.04;
			const z0 = Math.sin(th) * r * 1.04;
			const y1 = ripple * cx - z0 * sx;
			const z1 = ripple * sx + z0 * cx;
			const x2 = x * cy + z1 * sy;
			const z2 = -x * sy + z1 * cy;
			out.push([x2, y1, z2, 0.28 + 1.45 * sweep + 0.15 * (1 - r), 0.82 + 0.38 * sweep]);
		}
	}
	return out;
}

/** Solving：双螺旋绕组球旋转收紧。 */
function buildSolving(t: number): OrbPoint[] {
	const strands = 2;
	const per = 116;
	const out: OrbPoint[] = [];
	const turns = 6.4 + 0.75 * Math.sin(t * 0.75);
	const ax = -0.3;
	const ay = t * 0.5;
	const cx = Math.cos(ax);
	const sx = Math.sin(ax);
	const cy = Math.cos(ay);
	const sy = Math.sin(ay);
	for (let s = 0; s < strands; s += 1) {
		for (let k = 0; k < per; k += 1) {
			const u = (k + 0.5) / per;
			const lat = (u - 0.5) * Math.PI * 0.94;
			const rad = Math.cos(lat);
			const y = Math.sin(lat);
			const ang = u * Math.PI * turns + s * Math.PI + t * 0.95;
			const x = Math.cos(ang) * rad;
			const z = Math.sin(ang) * rad;
			const y1 = y * cx - z * sx;
			const z1 = y * sx + z * cx;
			const x2 = x * cy + z1 * sy;
			const z2 = -x * sy + z1 * cy;
			const pulse = 0.82 + 0.38 * Math.sin(u * 12 - t * 2.4 + s * Math.PI);
			out.push([x2, y1, z2, pulse, 1]);
		}
	}
	return out;
}

/** Listening：球面纬度环上的同心波纹脉动。 */
function buildListening(t: number): OrbPoint[] {
	const base = fibSphere(200);
	const out: OrbPoint[] = [];
	const ax = -0.26;
	const ay = t * 0.16 + 0.2 * Math.sin(t * 0.3);
	const cx = Math.cos(ax);
	const sx = Math.sin(ax);
	const cy = Math.cos(ay);
	const sy = Math.sin(ay);
	const breath = 1 + 0.035 * Math.sin(t * 1.1);
	for (let i = 0; i < base.length; i += 1) {
		const p = base[i];
		if (p === undefined) continue;
		const u = (i + 0.5) / base.length;
		const wave = Math.sin(u * 17 - t * 2.9);
		const ripple = 1 + 0.055 * wave * (0.35 + 0.65 * Math.sin(u * Math.PI));
		const x = p[0] * ripple * breath;
		const y = p[1] * ripple * breath;
		const z = p[2] * ripple * breath;
		const x1 = x * cy + z * sy;
		const z1 = -x * sy + z * cy;
		const y2 = y * cx - z1 * sx;
		const z2 = y * sx + z1 * cx;
		out.push([x1, y2, z2, 0.86 + 0.42 * wave, 0.97 + 0.06 * wave]);
	}
	return out;
}

/** Connecting：左右两个点阵团 + 中间流动的弧形粒子桥。 */
function buildConnecting(t: number): OrbPoint[] {
	const clusterN = 80;
	const bridgeN = 64;
	const out: OrbPoint[] = [];
	const spread = 0.55 + 0.055 * Math.sin(t * 1.35);
	const rc = 0.4;
	const ax = -0.14;
	const cx = Math.cos(ax);
	const sx = Math.sin(ax);
	const bases = [fibSphere(clusterN), fibSphere(clusterN)] as const;
	const centers: readonly Vec3[] = [
		[-spread, 0.04 * Math.sin(t * 1.2), 0.06 * Math.cos(t * 1.1)],
		[spread, -0.04 * Math.sin(t * 1.2), -0.06 * Math.cos(t * 1.1)],
	];
	for (const [c, base] of bases.entries()) {
		const center = centers[c];
		if (center === undefined) continue;
		const spin = t * (c === 0 ? 0.55 : -0.55);
		for (const p of base) {
			const r = rotateY([p[0] * rc, p[1] * rc, p[2] * rc], spin);
			const x = r[0] + center[0];
			const y = r[1] + center[1];
			const z = r[2] + center[2];
			const y1 = y * cx - z * sx;
			const z1 = y * sx + z * cx;
			out.push([x, y1, z1, 0.95, 1]);
		}
	}
	for (let k = 0; k < bridgeN; k += 1) {
		const u = ((k + 0.5) / bridgeN + t * 0.15) % 1;
		const x = (u - 0.5) * 2 * spread;
		const arch = Math.sin(Math.PI * u);
		const y = arch * 0.27 * (1 + 0.18 * Math.sin(t * 2.2 + u * 8));
		const z = Math.sin(TAU * u) * 0.13;
		const y1 = y * cx - z * sx;
		const z1 = y * sx + z * cx;
		out.push([x, y1, z1, 0.45 + 1.05 * Math.pow(arch, 1.4), 0.88]);
	}
	return out;
}

/** Weaving：三股螺旋绞合的编织球，粒子沿纬向成束缠绕。 */
function buildWeaving(t: number): OrbPoint[] {
	const strands = 3;
	const per = 80;
	const out: OrbPoint[] = [];
	const ax = -0.32;
	const ay = 0.18 * Math.sin(t * 0.5);
	const cx = Math.cos(ax);
	const sx = Math.sin(ax);
	const cy = Math.cos(ay);
	const sy = Math.sin(ay);
	const twistTurns = 1.9;
	const twist = t * 1.0;
	for (let s = 0; s < strands; s += 1) {
		const ph = (s * TAU) / strands;
		for (let k = 0; k < per; k += 1) {
			const u = (k + 0.5) / per;
			const y0 = (1 - 2 * u) * 0.94;
			const rad = Math.sqrt(Math.max(0, 1 - y0 * y0)) * 0.96;
			const a = (y0 * Math.PI * twistTurns) / 2 + ph + twist;
			const x = Math.cos(a) * rad;
			const z = Math.sin(a) * rad;
			const y1 = y0 * cx - z * sx;
			const z1 = y0 * sx + z * cx;
			const x2 = x * cy + z1 * sy;
			const z2 = -x * sy + z1 * cy;
			out.push([x2, y1, z2, 0.84 + 0.32 * Math.sin(u * 9 - t * 1.8 + s * 1.3), 1]);
		}
	}
	return out;
}

/** Composing：三圈不同倾角的轨道环套叠旋转。 */
function buildComposing(t: number): OrbPoint[] {
	const rings: readonly {
		readonly R: number;
		readonly n: number;
		readonly sp: number;
		readonly tx: number;
		readonly tz: number;
	}[] = [
		{ R: 0.96, n: 82, sp: 0.55, tx: 0.25, tz: 0.12 },
		{ R: 0.7, n: 58, sp: -0.8, tx: 1.05, tz: -0.35 },
		{ R: 0.44, n: 38, sp: 1.15, tx: -0.55, tz: 0.8 },
	];
	const out: OrbPoint[] = [];
	const gy = t * 0.25;
	const cgy = Math.cos(gy);
	const sgy = Math.sin(gy);
	for (const [ri, ring] of rings.entries()) {
		const cx = Math.cos(ring.tx);
		const sx = Math.sin(ring.tx);
		const cz = Math.cos(ring.tz);
		const sz = Math.sin(ring.tz);
		for (let k = 0; k < ring.n; k += 1) {
			const a = (k / ring.n) * TAU + t * ring.sp;
			const x0 = Math.cos(a) * ring.R;
			const y0 = Math.sin(a) * ring.R;
			const y1 = y0 * cx;
			const z1 = y0 * sx;
			const xr = x0 * cz - y1 * sz;
			const yr = x0 * sz + y1 * cz;
			const x2 = xr * cgy + z1 * sgy;
			const z2 = -xr * sgy + z1 * cgy;
			const wave = 0.78 + 0.45 * Math.pow(0.5 + 0.5 * Math.sin(a * 3 + t * 2 + ri * 1.7), 2);
			out.push([x2, yr, z2, wave, 0.92 + 0.12 * (1 - ring.R)]);
		}
	}
	return out;
}

/** Breathing：整体缓慢膨胀 / 收缩的球体，粒子大小与亮度同步呼吸。 */
function buildBreathing(t: number): OrbPoint[] {
	const base = fibSphere(200);
	const out: OrbPoint[] = [];
	const breath = 0.5 - 0.5 * Math.cos(t * 1.25);
	const sc = 0.84 + 0.16 * breath;
	const ax = -0.2;
	const ay = t * 0.12;
	const cx = Math.cos(ax);
	const sx = Math.sin(ax);
	const cy = Math.cos(ay);
	const sy = Math.sin(ay);
	for (const p of base) {
		const x = p[0] * sc;
		const y = p[1] * sc;
		const z = p[2] * sc;
		const x1 = x * cy + z * sy;
		const z1 = -x * sy + z * cy;
		const y2 = y * cx - z1 * sx;
		const z2 = y * sx + z1 * cx;
		out.push([x1, y2, z2, 0.62 + 0.55 * breath, 0.88 + 0.26 * breath]);
	}
	return out;
}

const BUILDERS: Readonly<Record<ThinkingOrbState, (t: number) => OrbPoint[]>> = {
	working: buildWorking,
	searching: buildSearching,
	solving: buildSolving,
	listening: buildListening,
	connecting: buildConnecting,
	weaving: buildWeaving,
	composing: buildComposing,
	breathing: buildBreathing,
};

function parseRgb(color: string): readonly [number, number, number] {
	const match = /rgba?\(\s*(\d+)[,\s]+(\d+)[,\s]+(\d+)/.exec(color);
	if (match === null) return FALLBACK_RGB;
	return [Number(match[1]), Number(match[2]), Number(match[3])];
}

function drawOrb(
	ctx: CanvasRenderingContext2D,
	state: ThinkingOrbState,
	size: number,
	dpr: number,
	time: number,
	rgb: readonly [number, number, number],
): void {
	ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
	ctx.clearRect(0, 0, size, size);

	const pts = BUILDERS[state](time);
	const cx = size / 2;
	const cy = size / 2;
	const radius = size * 0.335;
	// 18–20px 行内尺寸降低密度、缩小粒子，保持点阵可辨而不是糊成一团。
	const step = size <= 22 ? 3 : 1;
	const dotRadius = Math.max(0.5, size * 0.0155);
	const buckets: number[][] = Array.from({ length: ALPHA_BUCKETS }, () => []);

	for (let i = 0; i < pts.length; i += step) {
		const p = pts[i];
		if (p === undefined) continue;
		const x = p[0];
		const y = p[1];
		const z = p[2];
		const alphaMul = p[3] ?? 1;
		const sizeMul = p[4] ?? 1;
		const persp = CAM_D / (CAM_D - z);
		const sx = cx + x * radius * persp;
		const sy = cy - y * radius * persp;
		const front = Math.min(1, Math.max(0, (z + 1) / 2));
		const depth = 0.22 + 0.78 * Math.pow(front, 1.1);
		const alpha = Math.min(1, Math.max(0, alphaMul * depth * 0.98));
		if (alpha < 0.03) continue;
		const rad = dotRadius * sizeMul * (0.72 + 0.42 * persp);
		const bucket = Math.min(ALPHA_BUCKETS - 1, Math.floor(alpha * ALPHA_BUCKETS));
		buckets[bucket]?.push(sx, sy, rad);
	}

	for (let b = 0; b < ALPHA_BUCKETS; b += 1) {
		const arr = buckets[b];
		if (arr === undefined || arr.length === 0) continue;
		const alpha = (b + 0.75) / ALPHA_BUCKETS;
		ctx.fillStyle = `rgba(${rgb[0]},${rgb[1]},${rgb[2]},${alpha.toFixed(3)})`;
		ctx.beginPath();
		for (let k = 0; k < arr.length; k += 3) {
			const x = arr[k];
			const y = arr[k + 1];
			const r = arr[k + 2];
			if (x === undefined || y === undefined || r === undefined) continue;
			ctx.moveTo(x + r, y);
			ctx.arc(x, y, r, 0, TAU);
		}
		ctx.fill();
	}
}

export function ThinkingOrb({
	state,
	size = 18,
}: {
	readonly state: ThinkingOrbState;
	readonly size?: number;
}): JSX.Element {
	const canvasRef = useRef<HTMLCanvasElement>(null);

	useEffect(() => {
		const canvas = canvasRef.current;
		if (canvas === null) return;
		// 缺少 matchMedia 的非浏览器 DOM（测试环境 / SSR）不启动 Canvas 动画
		if (typeof window.matchMedia !== "function") return;
		let ctx: CanvasRenderingContext2D | null = null;
		try {
			ctx = canvas.getContext("2d");
		} catch {
			return;
		}
		if (ctx === null) return;

		const context = ctx;
		const dpr = Math.min(2, window.devicePixelRatio || 1);
		canvas.width = Math.round(size * dpr);
		canvas.height = Math.round(size * dpr);
		const staticFrame = window.matchMedia("(prefers-reduced-motion: reduce)").matches;
		if (staticFrame) {
			drawOrb(context, state, size, dpr, 1.2, parseRgb(getComputedStyle(canvas).color));
			return;
		}

		let frame = 0;
		let last = performance.now();
		let time = 0;
		const render = (now: number): void => {
			const dt = Math.min(0.05, Math.max(0, (now - last) / 1000));
			last = now;
			time += dt;
			drawOrb(context, state, size, dpr, time, parseRgb(getComputedStyle(canvas).color));
			frame = requestAnimationFrame(render);
		};
		frame = requestAnimationFrame(render);
		return () => cancelAnimationFrame(frame);
	}, [state, size]);

	return (
		<canvas
			ref={canvasRef}
			className="thinking-orb"
			data-state={state}
			aria-hidden="true"
			style={{ width: size, height: size }}
		/>
	);
}
