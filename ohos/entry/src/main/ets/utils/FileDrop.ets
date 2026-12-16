import { BusinessError } from '@kit.BasicServicesKit';
import { unifiedDataChannel, uniformDataStruct, uniformTypeDescriptor } from '@kit.ArkData';
import { fileIo as fs, fileUri } from '@kit.CoreFileKit';

export interface DroppedFile {
  name: string;
  fd: number;
}

export const DROP_TYPES: string[] = [
  uniformTypeDescriptor.UniformDataType.FILE_URI,
  uniformTypeDescriptor.UniformDataType.FILE,
  uniformTypeDescriptor.UniformDataType.IMAGE,
  uniformTypeDescriptor.UniformDataType.VIDEO,
  uniformTypeDescriptor.UniformDataType.AUDIO,
];

function recordUri(record: unifiedDataChannel.UnifiedRecord): string {
  const types = record.getTypes();
  if (types.includes(uniformTypeDescriptor.UniformDataType.FILE_URI)) {
    const entry = record.getEntry(uniformTypeDescriptor.UniformDataType.FILE_URI) as uniformDataStruct.FileUri;
    return entry?.oriUri ?? '';
  }
  if (types.includes(uniformTypeDescriptor.UniformDataType.IMAGE)) return (record as unifiedDataChannel.Image).imageUri;
  if (types.includes(uniformTypeDescriptor.UniformDataType.VIDEO)) return (record as unifiedDataChannel.Video).videoUri;
  if (types.includes(uniformTypeDescriptor.UniformDataType.AUDIO)) return (record as unifiedDataChannel.Audio).audioUri;
  if (types.includes(uniformTypeDescriptor.UniformDataType.FILE)) return (record as unifiedDataChannel.File).uri;
  return '';
}

// 在 onDrop 内取出 URI 并打开只读句柄。只接收系统文件管理和媒体库授权的文件，
// 不解析纯文本路径，也不把外部文件名拼接到本应用的沙箱路径中。
export function openDrop(event: DragEvent, handles: fs.File[]): DroppedFile[] {
  try {
    const records = event.getData().getRecords();
    if (records.length === 0 || records.length > 64) throw new Error('一次可拖入 1 至 64 个文件');
    const names = new Set<string>();
    const files: DroppedFile[] = [];
    for (const record of records) {
      const uri = recordUri(record);
      if (!uri || (!uri.startsWith('file://docs/') && !uri.startsWith('file://media/'))) {
        throw new Error('请从文件管理或图库拖入本地文件');
      }
      const name = new fileUri.FileUri(uri).name;
      if (!name || name === '.' || name === '..' || /[/\\\x00]/.test(name)) throw new Error('文件名不可用');
      if (names.has(name)) throw new Error('有同名文件，请分开拖入');
      names.add(name);
      const file = fs.openSync(uri, fs.OpenMode.READ_ONLY);
      handles.push(file);
      if (!fs.statSync(file.fd).isFile()) throw new Error('暂不支持拖入文件夹');
      files.push({ name: name, fd: file.fd });
    }
    return files;
  } catch (e) {
    if (e instanceof Error && !(e as BusinessError).code) throw e;
    throw new Error('无法读取拖入的文件，请确认文件已下载并允许访问');
  }
}

export function closeDrop(handles: fs.File[]): void {
  for (const file of handles) {
    try {
      fs.closeSync(file);
    } catch (_) {
      // 继续释放同一批的其他文件。
    }
  }
}
