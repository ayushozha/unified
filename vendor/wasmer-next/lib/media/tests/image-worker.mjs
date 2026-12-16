import { createRemoteImages } from "../browser/external-images.mjs";

self.onmessage = ({ data: { port, target, color } }) => {
  const images = createRemoteImages(port);
  const videoFrame = new VideoFrame(color, { format: "RGBA", codedWidth: 2, codedHeight: 2, timestamp: 0 });
  const token = images.export(target, videoFrame);
  if (images.export(target, videoFrame) !== token) throw new Error("Export should be stable");
  self.postMessage({ token });
  self.onmessage = () => {
    images.closeFrame(videoFrame);
    videoFrame.close();
    images.close();
    self.postMessage({ closed: true });
  };
};
