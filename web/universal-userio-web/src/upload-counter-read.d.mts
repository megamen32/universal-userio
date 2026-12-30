export type UploadReceipt = {
  upload_id: string
  filename: string
  mime_type: string
  size: number
  sha256?: string
  state?: string
}
type UploadStatus = UploadReceipt | {state:'absent'}
type ExpectedUpload = Pick<UploadReceipt,'filename'|'mime_type'|'size'|'sha256'>
export declare function stageWithCounterRead(write:()=>Promise<UploadReceipt>,
  read:()=>Promise<UploadStatus>,expected:ExpectedUpload):Promise<UploadReceipt>
