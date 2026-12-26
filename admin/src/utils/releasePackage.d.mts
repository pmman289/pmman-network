interface PackageMetadata {
  version: string;
  role: string | null;
}
export const packageHeaderBytes: number;
export function isUpdateFileName(name: string): boolean;
export function readPackageMetadata(bytes: Uint8Array): PackageMetadata | null;
export function isUpdatePackage(
  metadata: PackageMetadata | null,
  version: string,
  compare: (left: string, right: string) => number,
): boolean;
