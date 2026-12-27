<script setup lang="ts">
import { useId } from "vue";
import BrandMark from "./BrandMark.vue";
import PathLight from "./PathLight.vue";

// Orthographic projection of the latitude rings of a sphere. Each dotted
// latitude is a single stroke. There is no ticker or per-frame DOM update.
const id = useId();
const latitudes = Array.from({ length: 69 }, (_, i) => {
  const angle = ((i - 34) * Math.PI) / 70;
  const radius = 176 * Math.cos(angle);
  const y = 300 + 167 * Math.sin(angle);
  const half = `a${radius} ${radius * 0.315} 0 0 0 ${radius * 2} 0`;
  return {
    d: `M${300 - radius} ${y} ${half}`,
    weight: 1.1 + 1.45 * Math.cos(angle),
    step: 0.2 + 5.5 * Math.cos(angle),
  };
});
const arcs = [
  "M67 362 C100 208 360 119 503 205 C612 270 443 411 287 422 C161 431 48 417 67 362",
  "M109 181 C190 57 463 243 503 380 C551 536 265 447 148 291 Q87 215 109 181",
  "M285 76 C165 133 211 421 316 501 C457 608 434 103 330 73 Q306 65 285 76",
];
</script>
<template>
  <div class="pn-scene">
    <BrandMark />
    <div class="orbital" aria-hidden="true">
      <svg viewBox="0 0 600 600" fill="none">
        <defs>
          <radialGradient :id="id + '-core'" cx="70%" cy="24%" r="80%">
            <stop stop-color="#527bff" />
            <stop offset=".54" stop-color="#233bc2" />
            <stop offset=".89" stop-color="#142373" />
            <stop offset=".97" stop-color="#304dc9" />
            <stop offset="1" stop-color="#579dff" />
          </radialGradient>
          <linearGradient :id="id + '-light'" x1="0" y1=".4" x2=".85" y2=".05">
            <stop stop-color="#bcecff" stop-opacity=".95" />
            <stop offset=".37" stop-color="#9fcfff" stop-opacity=".3" />
            <stop offset=".66" stop-color="#99e1ff" stop-opacity=".95" />
            <stop offset="1" stop-color="#dbf6ff" />
          </linearGradient>
          <linearGradient :id="id + '-track'" x1="0" y1=".1" x2=".82" y2=".9">
            <stop stop-color="#8ab7ff" />
            <stop offset=".5" stop-color="#fcfdff" />
            <stop offset="1" stop-color="#3ddaff" />
          </linearGradient>
          <radialGradient :id="id + '-glow'">
            <stop stop-color="white" stop-opacity=".9" />
            <stop offset=".25" stop-color="#5afcff" stop-opacity=".75" />
            <stop offset="1" stop-color="#369fff" stop-opacity="0" />
          </radialGradient>
        </defs>
        <g stroke="#8db5ff" stroke-width=".85" opacity=".32">
          <circle cx="300" cy="300" r="268" stroke-dasharray="2 10" />
          <circle cx="300" cy="300" r="232" />
          <circle cx="300" cy="300" r="198" stroke-dasharray="1 5" />
        </g>
        <g :stroke="`url(#${id}-track)`" opacity=".55">
          <path v-for="d in arcs" :key="d" :d="d" />
        </g>
        <circle cx="300" cy="300" r="176" :fill="`url(#${id}-core)`" />
        <g
          transform="rotate(-28 300 300)"
          stroke="#afd5ff"
          stroke-linecap="round"
        >
          <path
            v-for="ring in latitudes"
            :key="ring.d"
            :d="ring.d"
            :stroke-width="ring.weight"
            :stroke-dasharray="`.1 ${ring.step}`"
            opacity=".76"
          />
          <circle
            cx="300"
            cy="300"
            r="176"
            :stroke="`url(#${id}-light)`"
            stroke-width="2"
          />
        </g>
        <g
          :stroke="`url(#${id}-track)`"
          stroke-width="1.6"
          stroke-linecap="round"
        >
          <path d="M503 205 C612 270 443 411 287 422 C161 431 48 417 67 362" />
          <path d="M503 380 C551 536 265 447 148 291 Q87 215 109 181" />
          <path d="M285 76 C165 133 211 421 316 501" />
        </g>
        <PathLight
          v-for="(d, i) in arcs"
          :key="d"
          :path="d"
          :phase="[0.72, 0.54, 0.13][i]!"
          :style="{ '--period': `${16 + i * 3}s` }"
        >
          <circle r="24" :fill="`url(#${id}-glow)`" />
          <circle r="5.5" fill="white" />
          <circle r="11" stroke="#c2faff" opacity=".52" />
        </PathLight>
        <g fill="#e4f7ff">
          <circle cx="144" cy="128" r="3" />
          <circle cx="489" cy="434" r="3" />
          <circle cx="79" cy="267" r="2" />
          <circle cx="383" cy="80" r="2" />
          <circle cx="211" cy="517" r="2" />
        </g>
      </svg>
    </div>
    <div class="pn-tech" aria-label="网络技术">
      <svg
        viewBox="0 0 24 24"
        width="17"
        height="17"
        fill="none"
        stroke="currentColor"
        stroke-width="1.8"
        stroke-linejoin="round"
        aria-hidden="true"
      >
        <path d="M12 2 4 5v7c0 5 5 8 8 10 3-2 8-5 8-10V5z" />
        <path d="m8.5 11 2.5 2.5 5-5" />
      </svg>
      WireGuard <span></span> IPv4 / IPv6
    </div>
  </div>
</template>

<style scoped>
.pn-scene {
  --pn-ink: white;
  flex: 0 0 45%;
  display: grid;
  grid-template-rows: auto minmax(0, 1fr) auto;
  overflow: hidden;
  align-items: center;
  position: relative;
  isolation: isolate;
  color: #fff;
  background:
    radial-gradient(ellipse at 88% 14%, #3858df90, transparent 60%),
    radial-gradient(ellipse at 20% 97%, #1c4bdd, transparent 55%),
    linear-gradient(150deg, #0a1b57, #1e32a4 55%, #111e65);
}
.pn-scene::before {
  content: "";
  background-image: radial-gradient(#bedcff54 1px, transparent 1px);
  background-size: 28px 28px;
  position: absolute;
  inset: 0;
  mask-image: linear-gradient(
    0deg,
    transparent 0%,
    #0006 20%,
    #0006 80%,
    transparent 100%
  );
  z-index: -1;
}
.pn-scene .pn-brand {
  justify-self: start;
  margin: clamp(28px, 4vw, 58px);
  z-index: 1;
}
.pn-scene :deep(.pn-brand svg) {
  color: #2b4cd4;
  background: white;
}
.orbital {
  min-height: 0;
  height: 100%;
  display: grid;
  place-items: center;
  isolation: isolate;
}
.orbital::before {
  content: "";
  position: absolute;
  inset: 8% -20%;
  background: radial-gradient(
    closest-side,
    #669affbd 30%,
    #3a6dff80 55%,
    transparent
  );
  z-index: -1;
}
.orbital svg {
  width: min(119%, 90vh, 850px);
  max-width: none;
  flex: none;
  animation: orbit-reveal 1.1s var(--pn-out);
  position: absolute;
}
.pn-tech {
  position: relative;
  display: flex;
  gap: 9px;
  align-items: center;
  margin: clamp(28px, 4vw, 58px);
  font: 500 13px/1.5 var(--pn-font);
  color: #e0ecff;
  letter-spacing: 0.02em;
}
.pn-tech span {
  height: 12px;
  width: 1px;
  background: #e0ecff7d;
  margin: 0 6px;
}
@keyframes orbit-reveal {
  from {
    opacity: 0;
    transform: scale(0.92) rotate(-10deg);
  }
}
@media (max-width: 700px) {
  .pn-scene {
    display: none;
  }
}
</style>
