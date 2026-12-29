// A missing acknowledgement is not a failed staging operation. Read the
// original request first; only a proven absent row allows the same write.
export async function stageWithCounterRead(write,read,expected) {
  try {
    return await write()
  } catch (originalError) {
    const status=await read()
    if (status.state==='absent') {
      try {return await write()}
      catch { // The retry itself may have committed before losing its response.
        const replay=await read()
        if (replay.state==='absent') throw originalError
        return matchingReceipt(replay,expected)
      }
    }
    return matchingReceipt(status,expected)
  }
}

function matchingReceipt(status,expected) {
  if (!('upload_id' in status) || status.state!=='staged' ||
      status.filename!==expected.filename || status.mime_type!==expected.mime_type ||
      status.size!==expected.size || (expected.sha256 && status.sha256!==expected.sha256)) {
    throw new Error('upload_receipt_conflict')
  }
  return status
}
