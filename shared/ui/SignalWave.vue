<script setup lang="ts">
import { useId } from "vue";
import PathLight from "./PathLight.vue";

// A bundle of curved fibres, not a traffic graph. The two envelopes cross
// twice, then converge on the connection control at the centre.
const gradient = useId();
function strand(t: number) {
  const bend = Math.sin(t * Math.PI);
  return [
    `M-20 ${45 + t * 115}`,
    `C${92 + 35 * t} ${218 - 23 * t} ${110 + t * 105} ${-63 + 302 * t} 282 ${112 + 32 * t - bend * 39}`,
    `S403 128 518 ${105 + 21 * t + bend * 11}`,
    `C${701 - 88 * t} ${285 - 341 * t} ${647 + 20 * t} ${-73 + 153 * t} 820 ${111 + 57 * t}`,
  ].join(" ");
}
const paths = Array.from({ length: 36 }, (_, i) => strand(i / 35));
const lights = [0.18, 0.54, 0.84].map(strand);
</script>

<template>
  <svg
    aria-hidden="true"
    class="pn-wave"
    viewBox="0 0 800 230"
    fill="none"
    preserveAspectRatio="none"
  >
    <defs>
      <linearGradient :id="gradient">
        <stop stop-color="var(--wave-far)" stop-opacity=".28" />
        <stop offset=".21" stop-color="var(--wave-ink)" stop-opacity=".74" />
        <stop offset=".5" stop-color="var(--wave-ink)" stop-opacity=".25" />
        <stop offset=".78" stop-color="var(--wave-shift)" stop-opacity=".68" />
        <stop offset="1" stop-color="var(--wave-ink)" stop-opacity=".28" />
      </linearGradient>
    </defs>
    <g :stroke="`url(#${gradient})`" stroke-width=".75">
      <path v-for="d in paths" :key="d" :d="d" />
    </g>
    <g class="wave-lights" fill="var(--wave-ink)">
      <PathLight
        v-for="(path, index) in lights"
        :key="path"
        :path="path"
        :phase="0.13 + index * 0.34"
      >
        <circle r="8" opacity=".17" />
        <circle r="3" stroke="var(--pn-surface)" stroke-width="1.4" />
      </PathLight>
    </g>
  </svg>
</template>

<style scoped>
.pn-wave {
  --wave-far: #53afff;
  pointer-events: none;
  width: 100%;
  height: 100%;
}
.wave-lights {
  --period: var(--wave-period, 7s);
}
</style>
