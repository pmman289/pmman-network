import assert from 'node:assert/strict';
import { test } from 'node:test';
import { compare } from 'semver';
import {
  isUpdateFileName,
  isUpdatePackage,
  readPackageMetadata,
} from '../src/utils/releasePackage.mjs';

test('the original setup name is rejected before the browser assigns a multipart name', () => {
  for (const name of [
    'Pmman Network_0.2.0-alpha_x64-setup.exe',
    'Pmman Network_0.1.25-alpha_no-webview2_x64-SETUP.EXE',
    'Setup.exe',
    'update.msi',
  ])
    assert.equal(isUpdateFileName(name), false);
  assert.equal(isUpdateFileName('Pmman-Network-0.2.0-alpha-x64-update.exe'), true);
});

test('version matching and update roles follow the same SemVer boundary for both channels', () => {
  for (const [version, legacy] of [
    ['0.1.25-alpha', true],
    ['0.2.0-0', true],
    ['0.2.0-alpha', false],
    ['0.2.0-alpha.1', false],
    ['0.2.0', false],
  ]) {
    assert.equal(isUpdatePackage({ version, role: null }, version, compare), legacy);
    assert.equal(isUpdatePackage({ version, role: 'update' }, version, compare), true);
    assert.equal(isUpdatePackage({ version, role: 'update' }, '1.0.0', compare), false);
    for (const role of ['system-webview', 'full', 'unknown', '', 'Update'])
      assert.equal(isUpdatePackage({ version, role }, version, compare), false);
  }
});

test('missing or unrelated resources cannot supply the update role', () => {
  const decoy = Buffer.from('MZ\0PmmanPackageRole\0update\0', 'utf16le');
  for (const bytes of [new Uint8Array(), decoy, new Uint8Array(4096)]) {
    const metadata = readPackageMetadata(bytes);
    assert.equal(metadata, null);
    assert.equal(isUpdatePackage(metadata, '0.1.25-alpha', compare), false);
  }
});
