import assert from 'node:assert';
import { readFileSync } from 'node:fs';
const source = readFileSync(new URL('./modes.js', import.meta.url), 'utf8');
const { detect } = await import('data:text/javascript,' + encodeURIComponent(source));

assert.equal(detect(['package.json']), 'web');
assert.equal(detect(['Cargo.toml', 'package.json']), 'rust');
assert.equal(detect(['a.sql']), 'data');
assert.equal(detect([]), 'java');
assert.equal(detect(['main.c']), 'c');
assert.equal(detect(['main.cpp']), 'cpp');
assert.equal(detect(['AndroidManifest.xml', 'build.gradle']), 'android');
assert.equal(detect(['Package.swift']), 'apple');
assert.equal(detect(['playwright.config.ts', 'package.json']), 'qa');
assert.equal(detect(['a.ipynb', 'requirements.txt']), 'science');
assert.equal(detect(['README.md']), 'docs');
assert.equal(detect(['README.md', 'Cargo.toml']), 'rust');
console.log('modes ok');
